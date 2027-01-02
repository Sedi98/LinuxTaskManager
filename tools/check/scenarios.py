"""What a person would do, one function per area. Each runs in its own desktop, several at once.

Only touch processes started here, and never start, stop or change a real service.
Give every scenario its own first digits for `sleep`, so searches can't match another's.
"""
import glob, json, os, shutil, signal, subprocess, sys, tempfile, threading, time
from lib import *

started = []
def start(*args):
    started.append(subprocess.Popen(args)); return started[-1]
def scoped(n):
    """A `sleep` that is listed as an app of its own."""
    return start('systemd-run', '--user', '--scope', '-q', 'sleep', str(n))

def tasks():
    s = [start('sleep', str(71001 + i)) for i in range(4)]
    a = App('tasks', page='Details')
    def pick(i): a.search(f'sleep {71001 + i}'); a.do('click role:cell label:sleep', 'wait 200')
    pick(0); a.do('click label:"End task"', 'wait 700'); check('End task button', s[0].poll() == -15, s[0].poll())
    pick(1); a.do('key delete', 'wait 700'); check('Delete key', s[1].poll() == -15, s[1].poll())
    pick(2); a.menu('sleep', 'Suspend'); check('Suspend', stat(s[2].pid)[0] == 'T')
    a.do('wait 1300'); a.menu('sleep', 'Resume'); check('Resume', stat(s[2].pid)[0] == 'S')
    a.do('click role:cell label:sleep right', 'wait 400', 'click label:"Set priority"', 'wait 500'); a.shot('priority-menu'); a.do('click role:menuitem label:Low', 'wait 700'); check('Priority Low', stat(s[2].pid)[16] == '15', stat(s[2].pid)[16])
    a.menu('sleep', 'Force end…'); check('Force end asks', s[2].poll() is None)
    a.do('click label:"Force end"', 'wait 700'); check('Force end', s[2].poll() == -9, s[2].poll())
    check('other process survives', s[3].poll() is None)
    return a

def table():
    tree, lone = start('sh', '-c', ': tmtree; sleep 62001 & wait'), start('sleep', '62002')
    a = App('table', page='Details')
    def cpu():
        cells = [r['label'].split(', ') for r in a.rows()]
        return [float(v[:-1]) for v in (next((c for c in r if c.endswith('%')), '') for r in cells) if v]
    a.do('click label:"Sort by CPU"', 'wait 400'); x = cpu(); a.do('click label:"Sort by CPU"', 'wait 400'); y = cpu()
    check('sorts by CPU both ways', len(x) > 5 and {tuple(x), tuple(y)} >= {tuple(sorted(x)), tuple(sorted(y, reverse=True))}
          or len(x) > 5 and {tuple(x), tuple(y)} >= {tuple(sorted(y)), tuple(sorted(x, reverse=True))}, (x[:6], y[:6]))
    a.go('Processes'); a.do('click label:"Collapse Apps"', 'wait 400', 'click label:"Expand Apps"', 'wait 400')
    group = next((l for l in a.labels('role:button') if l.startswith('Expand ')), None)
    if group:
        a.do(f'click label:"{group}"', 'wait 400')
        check('group expands', len(a.labels(f'label:"{group.replace("Expand", "Collapse")}"')) == 1, group)
    a.search('sleep 62002'); a.menu('sleep', 'Go to details')
    a.search('sleep 62002')  # keeps the selection, and brings its row into view wherever it sorts
    chosen = [r['label'] for r in a.rows() if r.get('selected')]
    check('Go to details selects the process', len(chosen) == 1 and f'sleep, {lone.pid},' in chosen[0], chosen)
    child = subprocess.run(['pgrep', '-P', str(tree.pid)], capture_output=True, text=True).stdout.strip()
    a.search('tmtree'); found = [r['label'] for r in a.rows() if r['label'].startswith(f'sh, {tree.pid},')]
    check('finds the tree', len(found) == 1, found)
    if len(found) == 1:
        a.menu('sh', 'End process tree…'); check('End process tree asks', tree.poll() is None)
        a.do('click label:"End tree"', 'wait 900')
        check('End process tree', tree.poll() is not None and not os.path.exists('/proc/' + child))
    check('other process survives', lone.poll() is None)
    return a

def processes():
    x = scoped(53001); a = App('processes')
    a.search('53001'); ask = ('click role:cell label:sleep', 'wait 300', 'click role:button label:"Efficiency mode"', 'wait 700')
    a.do(*ask); check('Efficiency mode asks', stat(x.pid)[16] == '0' and len(a.labels('role:button label:"Turn on"')) == 1); a.shot('efficiency-asks')
    a.do('click role:button label:Cancel', 'wait 500'); check('Cancel keeps the priority', stat(x.pid)[16] == '0')
    a.do(*ask); a.do('click role:button label:"Turn on"', 'wait 2000')
    check('Efficiency mode sets the lowest priority', stat(x.pid)[16] == '19', stat(x.pid)[16]); a.shot('efficiency')
    a.search(''); a.do('resize 720 480'); a.shot('processes-small')
    a.do('click role:button label:View', 'wait 500'); a.shot('view-menu-small'); a.do('key escape', 'wait 300', 'resize 1360 900')
    a.go('Settings'); a.choose('Theme: Light', 'Dark'); a.go('Processes')
    for item in ('Memory', 'Disk', 'Network'): a.do('click role:button label:View', 'wait 400', f'click role:menuitem label:"{item}"', 'wait 500')
    a.do('click role:button label:View', 'wait 500'); a.shot('percent-dark')
    return a

def view():
    """The View menu, and the columns that start hidden."""
    # Not `sleep`: loose processes of one name form a group, and other scenarios start those.
    start('systemd-run', '--user', '--scope', '-q', 'tail', '-s', '54001', '-f', '/dev/null'); a = App('view')
    def pick(item, role='menuitem'): a.do('click role:button label:View', 'wait 400', f'click role:{role} label:"{item}"', 'wait 700')
    def opened(): return [l for l in a.labels('role:button') if l.startswith('Collapse ') and l not in SECTIONS]
    def closed(): return [l for l in a.labels('role:button') if l.startswith('Expand ')]
    SECTIONS = ['Collapse Apps', 'Collapse Background processes', 'Collapse System processes', 'Collapse sidebar']
    a.do('click label:"Collapse Apps"', 'wait 400'); check('a heading is closed', 'Expand Apps' in closed(), closed())
    pick('Expand all'); check('Expand all', opened() and not closed(), (opened(), closed())); a.shot('expanded')
    a.do('click role:button label:View', 'wait 500'); a.shot('view-menu'); a.do('key escape', 'wait 300')
    pick('Collapse all'); check('Collapse all leaves headings open', not opened() and 'Collapse Apps' in a.labels('role:button'), opened())
    pick('Group by type'); check('no headings without types', 'Collapse Apps' not in a.labels('role:button') and not a.settings()['group_by_type']); a.shot('ungrouped')
    pick('Memory'); pick('Disk'); check('percent is saved', a.settings()['percent'] == {'memory': True, 'disk': True, 'network': False}, a.settings())
    a.search('54001'); row = next((r['label'] for r in a.rows() if r['label'].startswith('tail,')), ''); check('memory and disk as percent', row.count('%') == 4 and ' KB' not in row, row)
    a.close(); a = App('view', keep=True); check('ungrouped when opened again', 'Collapse Apps' not in a.labels('role:button'))
    for name in ('Type', 'Publisher', 'Process name', 'Command line'):
        a.do('click role:columnheader label:PID right', 'wait 400', f'click role:menuitem label:"{name}"', 'wait 500')
    a.do('resize 1390 900', 'wait 600'); a.search('54001'); row = next((r['label'] for r in a.rows() if r['label'].startswith('tail,')), '')
    owned = subprocess.run(['pacman', '-Qqo', '/usr/bin/tail'], capture_output=True, text=True).stdout.strip()
    check('origin columns', row.endswith(f'Background process, {owned}, tail, /usr/bin/tail -s 54001 -f /dev/null'), row)
    a.search(''); a.do('scroll role:columnheader label:CPU -900 0', 'wait 500'); a.shot('origin-columns')
    a.go('Users'); pick('Expand all'); check('Expand all on Users', bool(opened())); a.shot('users-expanded')
    return a

def history():
    """What an app has used, over several starts of it and of this program."""
    # The burning is done by a child that ends: only the app's group still knows about it.
    code = "import subprocess, sys, time; subprocess.run([sys.executable, '-c', 'import time\\nwhile time.process_time() < 2.2: pass']); time.sleep(97001)"
    def burn(n): p = start('systemd-run', '--user', '--scope', '-q', '--unit', f'app-tmhistory-{os.getpid():x}{n}.scope', 'python3', '-c', code); time.sleep(4); return p
    a = App('history', page='App history'); file = a.cfg + '/task-manager/app-history.json'
    def saved(): return json.load(open(file))
    def row(name='Tea Timer'):
        found = [r['label'] for r in a.rows() if r['label'].startswith(name + ',')]; return found[0] if len(found) == 1 else found
    def secs(name='Tea Timer'): r = row(name); return sum(int(n) * 60 ** i for i, n in enumerate(reversed(r.split(', ')[1].split(':')))) if r else -1
    a.close(); os.makedirs(a.cfg + '/data/applications'); open(a.cfg + '/data/applications/tmhistory.desktop', 'w').write('[Desktop Entry]\nType=Application\nName=Tea Timer\nExec=true\n')
    a = App('history', keep=True); x = burn(1); a.do('wait 1500'); a.shot('history')
    check('counts what has ended too', 2 <= secs() <= 4, row()); check('network is unknown without admin rights', str(row()).endswith(', –, –'), row())
    a.do('click role:cell label:"Tea Timer" right', 'wait 400'); found = a.labels('role:menuitem'); a.shot('history-menu'); a.do('key escape', 'wait 300')
    check('menu of a running app', 'Go to details' in found and 'Properties' in found, found)
    a.do('click role:button label:Close', quiet=True); a.proc.wait(5)
    s = saved(); check('saved when closed, for this user only', any(p['title'] == 'Tea Timer' for p in s['apps']) and os.stat(file).st_mode & 0o77 == 0)
    x.kill(); x.wait(); y = burn(2)
    a = App('history', keep=True); a.do('wait 800'); check('another start, while this program was closed', 4 <= secs() <= 8, row())
    check('only apps', not row('Linux kernel')); a.do('click role:button label:View', 'wait 400', 'click role:menuitem label:"Show history for all processes"', 'wait 700')
    a.search('Linux kernel'); check('all processes', secs('Linux kernel') >= 0 and a.settings()['full_history'], row('Linux kernel')); a.search('')
    y.kill(); y.wait(); a.do('wait 6000'); a.search('Tea Timer'); a.do('click role:cell label:"Tea Timer" right', 'wait 400'); found = a.labels('role:menuitem'); a.do('key escape', 'wait 300')
    check('an app that has ended stays', secs() >= 4 and found[-1:] == ['Search online'], (row(), found)); a.search('')
    ask = ('click role:button label:"Delete usage history…"', 'wait 600')
    a.do(*ask); a.shot('history-delete'); a.do('click role:button label:Cancel', 'wait 500'); a.search('Tea Timer'); check('Cancel keeps it', secs() >= 4, row())
    a.do(*ask, 'click role:button label:Delete', 'wait 2500'); check('deleted', row() == [] and not any(p['title'] == 'Tea Timer' for p in saved()['apps']), row())
    return a

def history_dark():
    """App history in the dark, small and paused, and the network column with a helper that can't count."""
    a = App('history_dark', page='App history', appearance=2, full_history=True, speed=3); a.do('click label:"Sort by CPU time"', 'wait 300', 'key f5', 'wait 1500'); a.shot('history-dark')
    a.do('click role:button label:View', 'wait 400'); a.shot('history-view-dark'); a.do('key escape', 'wait 300', 'resize 720 480', 'wait 500'); a.shot('history-small-dark')
    check('rows while paused', len(a.rows()) > 3, a.rows()); a.do('click role:button label:"Delete usage history…"', 'wait 600'); a.shot('history-delete-small')
    a.do('click role:button label:Delete', 'wait 1200'); check('deleting works while paused', len(a.rows()) <= 1, a.rows()); a.shot('history-empty')
    return a

def users():
    """Who is signed in, and commands about them. The fakes in `bin` list this user, root and polkitd."""
    import pwd; me = pwd.getpwuid(os.getuid()); full = me.pw_gecos.split(',')[0]
    a = App('users', page='Users', pkexec='accept'); a.do('wait 800')
    named = f'{full} ({me.pw_name})' if full and full != me.pw_name else me.pw_name
    def row(name): return next((r['label'] for r in a.rows() if r['label'].startswith(name + ',')), '')
    def menu(name): a.do(f'click role:cell label:"{name}" right', 'wait 500')
    def items(name): menu(name); found = a.labels('role:menuitem'); return found
    for name in ('ID', 'Session', 'Client name'): a.do('click role:columnheader label:PID right', 'wait 400', f'click role:menuitem label:"{name}"', 'wait 400')
    check('own session', row(me.pw_name).endswith(', 2, Desktop (tty2)'), row(me.pw_name))
    check('a session behind this one', ', Disconnected, ' in row('root') and row('root').endswith(', 7, Desktop (tty3)'), row('root'))
    check('a remote session', row('polkitd').endswith('c9, Remote (pts/9), 192.0.2.7'), row('polkitd')); a.do('scroll role:columnheader label:CPU -900 0', 'wait 500'); a.shot('users-columns'); a.do('scroll role:columnheader label:Memory 900 0', 'wait 300')
    a.do('click role:button label:View', 'wait 400'); a.shot('users-view-menu'); a.do('click role:menuitem label:"Show full account name"', 'wait 600')
    check('full name', row(named) != '' and a.settings()['full_names'], [r['label'] for r in a.rows()][:4])
    a.search(me.pw_name); check('search finds the account name too', row(named) != ''); a.search('')
    found = items(named); a.shot('users-menu'); a.do('key escape', 'wait 300')
    check('own menu', found == ['Disconnect', 'Sign off…', 'Send message…', 'Manage user accounts'], found)
    check('looking changes nothing', a.orders() == [])
    a.menu(f'"{named}"', 'Disconnect'); a.do('wait 500'); o = a.orders()
    check('Disconnect locks first', o == ['loginctl lock-session 2', 'busctl call org.freedesktop.DisplayManager /org/freedesktop/DisplayManager/Seat0 org.freedesktop.DisplayManager.Seat SwitchToGreeter'], o)
    a.menu(f'"{named}"', 'Sign off…'); a.shot('sign-off'); a.do('click role:button label:Cancel', 'wait 500'); check('Sign off asks', a.orders() == [])
    a.menu(f'"{named}"', 'Sign off…'); a.do('click role:button label:"Sign off"', 'wait 600'); o = a.orders()
    check('Sign off lets programs save', o == ['busctl --user call org.kde.Shutdown /Shutdown org.kde.Shutdown logout'], o)
    a.menu('root', 'Switch user'); a.do('wait 500'); o = a.orders(); check('Switch user locks first', o == ['loginctl lock-session 2', 'loginctl activate 7'], o)
    a.menu('root', 'Sign off…'); a.do('click role:button label:"Sign off"', 'wait 600'); o = a.orders(); check('Sign off somebody else', o == ['loginctl terminate-user 0'], o)
    a.do('click role:button label:View', 'wait 400', 'click role:menuitem label:"Show full account name"', 'wait 600'); check('account names again', row(me.pw_name) != '')
    a.menu('root', 'Send message…'); a.do('click role:button label:Send', 'wait 400'); check('an empty message stays', a.orders() == [] and a.labels('role:button label:Send') == ['Send'])
    a.do('type "Tea & cake?"', 'wait 300'); a.shot('message'); a.do('click role:button label:Send', 'wait 1800'); o = a.orders(); a.shot('message-sent')
    check('message to a desktop', len(o) == 2 and o[0] == 'runuser root' and f'Message from {named} Tea &amp; cake?' in o[1], o)
    a.menu('polkitd', 'Send message…'); a.do('type Hello', 'wait 300', 'click role:button label:Send', 'wait 1800'); o = a.orders()
    check('message to a terminal', o == [f'write polkitd pts/9 Message from {named}:', 'Hello'], o)
    return a

def users_small():
    """The same in the dark and in a small window, a refused password, and users who aren't signed in."""
    a = App('users_small', page='Users', appearance=2, pkexec='refuse'); a.do('wait 800')
    a.do('click role:cell label:root', 'wait 300', 'click role:button label:"More commands for the selected row"', 'wait 500')
    a.shot('users-menu-dark'); a.do('key escape', 'wait 300')
    a.menu('root', 'Send message…'); a.do('type Hello', 'wait 300', 'click role:button label:Send', 'wait 2000')
    check('a refused password sends nothing', a.orders() == [] and not a.labels('role:button label:Send'))
    a.do('click role:cell label:polkitd right', 'wait 400'); found = a.labels('role:menuitem'); a.do('key escape', 'wait 300')
    check('a remote user has no desktop here', found[:1] == ['Switch user (no desktop on this screen)'], found)
    a.do('click role:cell label:avahi right', 'wait 400'); found = a.labels('role:menuitem'); a.shot('users-not-signed-in')
    if found:
        check('not signed in', found[-1:] == ['Manage user accounts'] and not any('Sign off' in f for f in found), found)
        a.do('click role:menuitem label:"Manage user accounts"', 'wait 1200'); o = a.orders(); check('Manage user accounts', o == ['systemsettings kcm_users'], o)
    else: note('no avahi here')
    a.do('resize 720 480', 'wait 500'); a.menu('root', 'Send message…'); a.shot('message-small-dark'); a.do('key escape', 'wait 300')
    a.menu('root', 'Sign off…'); a.shot('sign-off-small-dark'); a.do('key escape', 'wait 300')
    return a

def system():
    """Startup apps, Services and Run new task."""
    a = App('system', page='Startup apps')
    app = 'KDE Connect'
    if a.labels(f'role:cell label:"{app}"'):
        a.do(f'click role:cell label:"{app}"', 'wait 200', 'click label:Disable', 'wait 900')
        f = a.cfg + '/autostart/org.kde.kdeconnect.daemon.desktop'
        check('Disable startup app', 'Hidden=true' in open(f).read())
        row = next(r['label'] for r in a.rows() if r['label'].startswith(app)); check('a changed entry keeps its publisher', ', kdeconnect,' in row, row)
        a.do('click label:Enable', 'wait 900'); check('Enable startup app', 'Hidden=false' in open(f).read())
    else: note('no', app, 'here: startup apps not checked')
    a.go('Services'); a.do('wait 1200'); a.search('bluetooth'); a.menu('bluetooth', 'Stop…'); a.do('click label:Cancel', 'wait 500')
    r = subprocess.run(['systemctl', 'is-active', 'bluetooth'], capture_output=True, text=True).stdout.strip()
    check('Cancel leaves the service running', r == 'active', r)
    marker = OUT + '/marker'
    if os.path.exists(marker): os.remove(marker)
    a.go('Processes'); a.do('click label:"Run new task…"', 'wait 400', f'type touch {marker}', 'key enter', 'wait 1200')
    check('Run new task', os.path.exists(marker))
    a.do('click label:"Run new task…"', 'wait 400', 'type nosuchprogram123', 'key enter', 'wait 900'); a.shot('no-such-program')
    return a

def properties(a):
    """What the open Properties dialog copies, read back by pasting it into the search box."""
    a.do('click role:button label:Copy', 'wait 400'); check('Copy keeps Properties open', len(a.labels('role:button label:Copy')) == 1)
    a.do('key escape', 'wait 500', 'key ctrl-f', 'key ctrl-a', 'key ctrl-v', 'wait 500')
    text = ' '.join(e.get('value') or '' for e in a.do('find label:Search', quiet=True).get('elements', [])); a.search(''); return text

def about():
    """Commands that look a process up: Properties, Search online and memory dumps."""
    code = 'import ctypes, time; ctypes.CDLL(None).prctl(0x59616d61, ctypes.c_ulong(-1), 0, 0, 0); time.sleep(91001)'
    x, y = start('/usr/bin/python3', '-c', code), start('sleep', '92001')
    a = App('about', page='Details', pkexec='accept')
    def dumps(pid): return glob.glob(f'/var/tmp/*-{pid}-*.core')
    a.search(str(x.pid)); name = next(r['label'] for r in a.rows() if f', {x.pid},' in r['label']).split(', ')[0]
    a.do(f'click role:cell label:"{name}" right', 'wait 500'); a.shot('about-menu'); a.do('key escape', 'wait 300')
    a.menu(f'"{name}"', 'Search online'); check('Search online sends only the name', a.opened() == f'https://duckduckgo.com/?q={name}%20linux', a.opened())
    a.menu(f'"{name}"', 'Open file location'); check('Open file location', a.opened() == '/usr/bin', a.opened())
    a.menu(f'"{name}"', 'Properties'); a.do('wait 700'); a.shot('properties')
    exe = os.path.realpath('/usr/bin/python3')
    text = properties(a); wanted = [f'Process ID: {x.pid}', f'Location: {exe}', f'{os.path.getsize(exe):,} bytes', 'Started: ' + time.strftime('%Y-%m-%d'), code]
    check('Properties', all(w in text for w in wanted), text); a.search(str(x.pid))
    a.menu(f'"{name}"', 'Create memory dump…'); a.shot('dump-asks'); check('a dump asks first', not dumps(x.pid))
    a.do('click role:button label:Create', 'wait 5000'); files = dumps(x.pid); check('memory dump', len(files) == 1, files)
    if files:
        check('the dump is complete and private', open(files[0], 'rb').read(4) == b'\x7fELF' and os.stat(files[0]).st_mode & 0o777 == 0o600)
        a.shot('dump-done'); a.do('click role:button label:"Open folder"', 'wait 600'); check('opens the folder of the dump', a.opened() == '/var/tmp', a.opened())
    check('the process goes on', x.poll() is None and stat(x.pid)[0] == 'S'); check('nothing is left behind', not glob.glob('/var/tmp/task-manager.*'))
    a.search(str(y.pid)); a.menu('sleep', 'Create memory dump…'); a.do('click role:button label:Create', 'wait 4000')
    a.shot('dump-failed'); check('a dump that fails leaves no file', not dumps(y.pid))
    a.search('kthreadd'); a.do('click role:cell label:kthreadd right', 'wait 500'); items = a.labels('role:menuitem')
    check('a kernel thread can only be looked up', items == ['Search online', 'Properties'], items); a.do('key escape', 'wait 300')
    a.go('Settings'); a.choose('Theme: Light', 'Dark'); a.go('Details'); a.do('resize 720 480'); a.search(str(x.pid))
    a.menu(f'"{name}"', 'Properties'); a.do('wait 700'); a.shot('properties-small-dark'); a.do('key escape', 'wait 500')
    a.do(f'click role:cell label:"{name}" right', 'wait 500'); a.shot('about-menu-small')
    return a

def links():
    """Going between services and processes, Open Services, and what Startup apps can look up."""
    fakes = OUT + '/fakes'; os.makedirs(fakes, exist_ok=True); marker = fakes + '/marker'
    with open(fakes + '/systemdgenie', 'w') as f: f.write(f'#!/bin/sh\ntouch {marker}\n')
    os.chmod(fakes + '/systemdgenie', 0o755)
    if os.path.exists(marker): os.remove(marker)
    a = App('links', page='Services', path=fakes)
    a.do('wait 1500'); a.do('click role:button label:"Open Services"', 'wait 1200'); check('Open Services', os.path.exists(marker))
    pid = subprocess.run(['systemctl', 'show', 'bluetooth', '-P', 'MainPID'], capture_output=True, text=True).stdout.strip()
    a.search('bluetooth'); a.do('click role:cell label:bluetooth right', 'wait 500'); a.shot('service-menu'); a.do('key escape', 'wait 300')
    row = next((r['label'] for r in a.rows() if r['label'].startswith('bluetooth,')), ''); check('service group', ', System, system,' in row, row)
    a.menu('bluetooth', 'Go to details'); a.do('wait 800'); a.shot('service-details')
    a.search('bluetooth')  # keeps the selection, and brings its row into view wherever it sorts
    chosen = [r['label'] for r in a.rows() if r.get('selected')]; check('service to its process', len(chosen) == 1 and f', {pid},' in chosen[0], chosen)
    a.close(); a = App('links', page='Details'); a.search('bluetoothd')  # Services has loaded nothing yet
    a.menu('bluetoothd', 'Go to service'); a.do('wait 2000'); a.shot('process-service')
    chosen = [r['label'] for r in a.rows() if r.get('selected')]; check('process to its service', len(chosen) == 1 and chosen[0].startswith('bluetooth,'), chosen)
    a.do('click role:cell label:bluetooth right', 'wait 500'); items = a.labels('role:menuitem'); check('says what Open Services needs', 'Open Services (needs SystemdGenie)' in items or shutil.which('systemdgenie'), items); a.shot('service-menu-missing'); a.do('key escape', 'wait 300')
    a.go('Startup apps'); a.do('wait 900'); app = next((r['label'].split(', ')[0] for r in a.rows() if ', Enabled,' in r['label'] or ', Disabled,' in r['label']), None)
    if app:
        a.menu(f'"{app}"', 'Properties'); a.do('wait 700'); a.shot('properties-startup'); text = properties(a); check('Properties of a startup app', f'Name: {app}' in text and 'Startup entry: /' in text, text)
        a.menu(f'"{app}"', 'Open file location'); check('its location', (a.opened() or '').startswith('/'), a.opened())
        a.menu(f'"{app}"', 'Search online'); check('its search', 'duckduckgo' in a.opened(), a.opened())
    else: note('no startup apps here')
    return a

def details():
    """The figures Details can show and where they come from."""
    x = start('sleep', '95001'); a = App('details', page='Details'); a.close()
    keys = ('name pid working_set peak delta commit faults io_reads io_writes io_read_bytes io_write_bytes handles session arch elevated '
            'description gpu gpu_engine gpu_memory priority').split()
    hidden = ('status', 'user', 'cpu', 'time', 'memory', 'threads', 'command')
    json.dump({'Details': {'columns': [{'key': k, 'shown': True} for k in keys] + [{'key': k, 'shown': False} for k in hidden], 'sort': 'working_set', 'descending': True}},
              open(a.cfg + '/task-manager/columns.json', 'w'))
    a = App('details', keep=True, size='1990x900'); a.do('wait 1500'); a.shot('details-figures')
    a.do('scroll role:columnheader label:"Page faults" -2000 0', 'wait 500'); a.shot('details-figures-end'); a.do('scroll role:columnheader label:Priority 2000 0', 'wait 500')
    a.search('sleep 95001'); row = next((r['label'] for r in a.rows() if f'sleep, {x.pid},' in r['label']), ''); c = row.split(', ')
    shown = dict(zip(keys, c)); note(row)
    check('memory figures', all(shown.get(k, '').endswith(('KB', 'MB')) for k in ('working_set', 'peak', 'commit')) and shown.get('delta') == '0 B', shown)
    check('counts', shown.get('io_reads', '').isdigit() and shown.get('handles') == str(len(os.listdir(f'/proc/{x.pid}/fd'))), shown)
    session = open(f'/proc/{x.pid}/sessionid').read(); check('session', shown.get('session') == ('–' if session == str(2**32 - 1) else session), shown)
    check('program', shown.get('elevated') == 'No' and shown.get('arch') not in ('', None), shown)
    desc = subprocess.run(['sh', '-c', "sed -n '/%DESC%/{n;p}' /var/lib/pacman/local/coreutils-*/desc"], capture_output=True, text=True).stdout.strip()
    if desc: check('description', desc in row, row)
    a.search(str(a.proc.pid)); row = next((r['label'] for r in a.rows() if f', {a.proc.pid},' in r['label']), '')
    check('a program without a package has no description', row.split(', No, ')[-1].split(', ')[0].endswith('%'), row); a.search('sleep 95001')
    a.search(''); a.go('Processes'); a.do('click role:columnheader label:PID right', 'wait 400', 'click role:menuitem label:"GPU engine"', 'wait 600', 'click label:"Sort by GPU"', 'wait 1500'); a.shot('gpu-engine')
    a.go('Settings'); a.choose('Theme: Light', 'Dark'); a.go('Details'); a.do('wait 700'); a.shot('details-figures-dark')
    return a

def scheduling():
    """Realtime priority and the choice of processors."""
    x = start('sleep', '96001'); a = App('scheduling', page='Details'); a.search('sleep 96001')
    before = os.sched_getaffinity(x.pid)
    def dialog(): a.menu('sleep', 'Set affinity…'); a.do('wait 400')
    dialog(); a.shot('affinity'); a.do('click role:checkbox label:"All processors"', 'wait 300', 'click role:button label:Apply', 'wait 500')
    check('no processor is no choice', len(a.labels('role:button label:Apply')) == 1 and os.sched_getaffinity(x.pid) == before); a.shot('affinity-none-early'); a.shot('affinity-none')
    first = min(before); a.do(f'click role:checkbox label:"CPU {first}"', 'wait 300', 'click role:button label:Apply', 'wait 800')
    check('affinity', os.sched_getaffinity(x.pid) == {first}, os.sched_getaffinity(x.pid))
    dialog(); a.do('click role:checkbox label:"All processors"', 'wait 300', 'click role:button label:Apply', 'wait 800')
    check('all processors again', os.sched_getaffinity(x.pid) == before, os.sched_getaffinity(x.pid))
    def priority(item): a.do('click role:cell label:sleep right', 'wait 400', 'click label:"Set priority"', 'wait 500', f'click role:menuitem label:"{item}"', 'wait 700')
    priority('Realtime…'); a.shot('realtime-asks'); check('Realtime asks', stat(x.pid)[38] == '0')
    a.do('click role:button label:"Set realtime"', 'wait 2500')
    import resource
    if resource.getrlimit(resource.RLIMIT_RTPRIO)[0]:
        check('Realtime', stat(x.pid)[38] == '2', stat(x.pid)[38])
        row = next((r['label'] for r in a.rows() if f'sleep, {x.pid},' in r['label']), ''); check('shows Realtime', ', Realtime, ' in row, row)
        priority('Normal'); check('Normal ends it', (stat(x.pid)[38], stat(x.pid)[16]) == ('0', '0'), stat(x.pid)[16])
    else: check('refused password changes nothing', stat(x.pid)[38] == '0')
    a.search(''); a.go('Settings'); a.choose('Theme: Light', 'Dark'); a.go('Details'); a.do('resize 720 480'); a.search('sleep 96001')
    dialog(); a.shot('affinity-small-dark'); return a

def window():
    """The window's size and the single window, on Wayland like the user's own desktop."""
    a = App('window', size=None, wayland=True); a.do('resize 1000 640', 'wait 1200')
    size = a.settings().get('size'); check('size is saved', bool(size) and abs(size[0] - 1000) < 60, size)
    for n in (1, 2):
        a.close(); a = App('window', size=None, wayland=True, keep=True)
        a.do('click label:"Collapse sidebar"' if n == 1 else 'click label:"Expand sidebar"', 'wait 900')
        check(f'same size when opened again ({n})', a.settings()['size'] == size, (size, a.settings()['size']))
    a.do('click 260 30 count=2', 'wait 1200'); s = a.settings()
    check('maximized is saved', s['maximized'] and s['size'] == size, s)
    a.close(); a = App('window', size=None, wayland=True, keep=True); a.do('wait 700')
    w = a.do('windows')['windows'][0]['width']; check('opens maximized', w >= 1390, w)
    a.do('click 260 30 count=2', 'wait 1200'); s = a.settings()
    check('returns to its size', not s['maximized'] and s['size'] == size, (size, s))
    a.do('resize 900 600', 'wait 100', 'click label:Close', quiet=True); a.proc.wait(5)  # closed before the size settles
    s = a.settings(); check('closing at once keeps the size', s['size'] == [900, 600], s)
    a = App('window', size=None, wayland=True, keep=True)
    code = a.launch_again(); check('second launch ends', code == 0, code)
    code = a.launch_again(XDG_ACTIVATION_TOKEN='not-a-real-token'); check('second launch with a token ends', code == 0, code)
    a.do('wait 500'); check('the first window lives on', a.proc.poll() is None and a.rows() != [])
    return a

def newtask():
    a = App('newtask'); marker = OUT + '/new task'
    if os.path.exists(marker): os.remove(marker)
    def run(command): a.do('key ctrl-n', 'wait 400', f"type \"{command}\"", 'key enter', 'wait 1500')
    run(f"touch '{marker}'"); check('runs a quoted path', os.path.exists(marker))
    run('true'); run('nosuchprogram123')
    file = a.cfg + '/task-manager/history.json'; h = json.load(open(file))
    check('remembers what ran, newest first', h == ['true', f"touch '{marker}'"], h)
    check('history is private', os.stat(file).st_mode & 0o77 == 0)
    os.remove(marker)
    a.do('key ctrl-n', 'wait 500'); a.shot('new-task')
    a.do('click label:"Recent commands"', 'wait 500'); a.shot('new-task-recent')
    shown = f"touch '{marker}'"; shown = shown if len(shown) <= 60 else shown[:59] + '…'
    a.do(f'click role:menuitem label:"{shown}"', 'wait 400', 'key enter', 'wait 1500')
    check('runs a recent command', os.path.exists(marker))
    a.do('key ctrl-n', 'wait 400', 'click label:"Recent commands"', 'wait 400', 'click label:"Clear recent commands"', 'wait 400')
    check('clears the recent commands', not os.path.exists(file)); a.do('key escape', 'wait 400')
    a.do('resize 720 480', 'key ctrl-n', 'wait 500'); a.shot('new-task-small')
    a.do('key escape', 'wait 300'); a.go('Settings'); a.shot('settings-small'); a.do('resize 1360 900'); a.choose('Theme: Light', 'Dark')
    a.do('key ctrl-n', 'wait 500'); a.shot('new-task-dark')
    a.do('click label:"Browse…"', 'wait 2500'); a.shot('new-task-browse')
    return a

def startup():
    """What startup apps cost, measuring it, and which of them run."""
    a = App('startup', page='Startup apps'); a.close(); file = a.cfg + '/task-manager/startup-impact.json'
    app, entry = 'KDE Connect', 'org.kde.kdeconnect.daemon.desktop'
    r = subprocess.run([BIN, '--measure-startup', '1'], env=a.env, timeout=10); found = json.load(open(file))['apps']
    check('measuring writes a private file and no window', r.returncode == 0 and os.stat(file).st_mode & 0o77 == 0)
    up = float(open('/proc/uptime').read().split()[0])
    if up > 600: check('apps that ran long before are not measured', entry not in found, found)
    json.dump({'apps': {entry: {'cpu': 1234000, 'disk': 2 << 20}}}, open(file, 'w'))
    a = App('startup', keep=True); top = Headers(a); a.do('wait 1200'); a.shot('startup')
    def row(): return next((r['label'] for r in a.rows() if r['label'].startswith(app + ',')), '')
    for name in ('Disk I/O at startup', 'CPU at startup'): a.do('click role:columnheader label:Status right', 'wait 400', f'click role:menuitem label:"{name}"', 'wait 500')
    if row():
        runs = 'Running' if subprocess.run(['pgrep', '-x', '-u', str(os.getuid()), 'kdeconnectd'], capture_output=True).stdout else ''
        check('impact, disk and time', f'{app}, Enabled, High, {runs}, ' in row() and '2.0 MB, 1,234 ms' in row(), row())
        a.do(f'click role:cell label:"{app}"', 'wait 200', 'click label:Disable', 'wait 1200'); check('a disabled app has no impact', ', Disabled, None, ' in row(), row())
    else: note('no', app, 'here')
    a.do('click label:"Sort by Startup impact"', 'wait 500'); a.shot('startup-columns'); a.do('resize 720 480', 'wait 500'); a.shot('startup-small'); a.do('resize 1360 900', 'wait 500')
    a.go('Settings'); switch = 'click role:switch label:"Measure startup apps"'; own = a.cfg + '/autostart/task-manager-startup.desktop'
    a.do(switch, 'wait 900'); a.shot('settings-measure')
    if subprocess.run(['systemctl', '--user', 'is-active', '-q', 'xdg-desktop-autostart.target']).returncode: note('no systemd startup here'); return a
    text = open(own).read() if os.path.exists(own) else ''; check('the entry that measures', f'Exec="{BIN}" --measure-startup\n' in text, text)
    check('the entry is valid', subprocess.run(['desktop-file-validate', own]).returncode == 0)
    a.go('Startup apps'); a.do('wait 900', 'click role:cell label:"Task Manager startup measurement"', 'wait 200', 'click label:Disable', 'wait 1000')
    a.go('Settings'); a.do(switch, 'wait 900'); check('Settings knows that it was switched off', 'Hidden=true' not in open(own).read())
    a.do(switch, 'wait 900'); check('no entry is left', not os.path.exists(own)); check('nothing real was changed', a.orders() == [])
    return a

def power():
    """Power usage, and starting the Plasma panel again. `systemctl` in `bin` only writes that down."""
    x = start('systemd-run', '--user', '--scope', '-q', 'sha256sum', '/dev/zero')
    a = App('power', appearance=2)
    for name in ('Power usage', 'Power usage trend'): a.do('click role:columnheader label:PID right', 'wait 400', f'click role:menuitem label:"{name}"', 'wait 500')
    a.do('click label:"Sort by CPU"', 'wait 300', 'resize 1390 900', 'wait 3000', 'scroll role:columnheader label:CPU -900 0', 'wait 500'); a.shot('power-dark')
    a.search('sha256sum'); row = next((r['label'] for r in a.rows() if r['label'].startswith('sha256sum,')), '')
    check('a busy processor takes power', row.endswith(('High, High', 'High, Moderate', 'Moderate, Moderate', 'Moderate, High')), row)
    a.search('plasmashell')
    group = next((r['label'].split(', ')[0] for r in a.rows() if 'plasmashell' in r['label'] and not r['label'].startswith(('Apps', 'Background'))), None)
    if group and subprocess.run(['systemctl', '--user', 'is-active', '-q', 'plasma-plasmashell.service']).returncode == 0:
        a.do('resize 720 480', 'wait 500'); a.do(f'click role:cell label:"{group}" right', 'wait 500'); a.shot('panel-menu')
        a.do('click role:menuitem label:"Restart…"', 'wait 600'); a.shot('panel-restart-early'); a.shot('panel-restart'); check('Restart asks', a.orders() == [])
        a.do('click role:button label:Cancel', 'wait 500'); check('Cancel restarts nothing', a.orders() == [])
        a.menu(f'"{group}"', 'Restart…'); a.do('click role:button label:Restart', 'wait 1000'); o = a.orders()
        check('Restart', o == [f'systemctl --user {verb} -- plasma-plasmashell.service' for verb in ('reset-failed', 'restart')], o)
    else: note('no Plasma panel here')
    a.do('resize 1360 900'); a.search('sha256sum'); a.do('click role:cell label:sha256sum right', 'wait 400'); items = a.labels('role:menuitem'); a.do('key escape', 'wait 300')
    check('only the panel can be restarted', items and 'Restart…' not in items, items)
    return a

class Headers:
    """The column headers of the open page."""
    def __init__(self, a): self.a = a
    def heads(self): return [(e['label'], e) for e in self.a.do('find role:columnheader', quiet=True).get('elements', [])]
    def names(self): return [n for n, _ in self.heads()]
    def box(self, name): b = dict(self.heads())[name]; b = b.get('bounds', b); return b['x'], b['y'], b['width'], b['height']
    def menu(self): self.a.do('click role:columnheader label:PID right', 'wait 500')

def columns():
    """Hiding, moving, resizing and sorting columns, and finding them the same way later."""
    a = App('columns', page='Details'); file = a.cfg + '/task-manager/columns.json'
    top = Headers(a); names, box, header_menu = top.names, top.box, top.menu
    def width(name): return box(name)[2]
    header_menu(); a.shot('columns-menu'); a.do('click role:menuitem label:Threads', 'wait 500')
    check('header menu hides a column', 'Threads' not in names() and 'PID' in names(), names())
    header_menu(); a.do('click role:menuitem label:"Select columns…"', 'wait 600'); a.shot('columns-dialog')
    a.do('click role:checkbox label:Status', 'wait 200', 'click role:button label:Cancel', 'wait 500')
    check('Cancel changes nothing', 'Status' in names(), names())
    header_menu(); a.do('click role:menuitem label:"Select columns…"', 'wait 600', 'click role:checkbox label:Status', 'wait 200',
        'click role:checkbox label:Threads', 'wait 200', 'click role:button label:Apply', 'wait 600')
    check('dialog hides and shows', 'Status' not in names() and 'Threads' in names(), names())
    # Past the middle of a header a dragged column lands after it, before the middle in front of it.
    x, y, w, h = box('CPU'); a.do(f'drag role:columnheader label:Memory to {x + 6} {y + h / 2}', 'wait 600')
    n = names(); check('dragging moves a column', n.index('Memory') + 1 == n.index('CPU'), n)
    x, y, w, h = box('Name'); a.do(f'drag role:columnheader label:Memory to {x + 6} {y + h / 2}', 'wait 600')
    check('nothing goes before Name', names() == n, names())
    x, y, w, h = box('CPU'); a.do(f'drag {x + w - 1} {y + h / 2} to {x + w + 59} {y + h / 2}', 'wait 800')
    check('dragging the edge widens a column', abs(width('CPU') - w - 60) < 6, (w, width('CPU')))
    a.do('click label:"Sort by PID"', 'wait 600'); pids = [int(r['label'].split(', ')[1]) for r in a.rows() if r['label'].split(', ')[1:2] and r['label'].split(', ')[1].isdigit()]
    check('sorts the moved table by the right column', len(pids) > 5 and pids == sorted(pids, reverse=True), pids[:8])
    before = [(n, round(width(n))) for n in names()]; a.shot('columns-changed')
    a.close(); a = top.a = App('columns', page='Details', keep=True)
    after = [(n, round(width(n))) for n in names()]; check('all of it comes back', after == before, (before, after))
    again = [int(r['label'].split(', ')[1]) for r in a.rows() if r['label'].split(', ')[1:2] and r['label'].split(', ')[1].isdigit()]
    check('sorting comes back', len(again) > 5 and again == sorted(again, reverse=True), again[:8])
    a.go('Processes'); check('other pages keep their own columns', 'Status' in names(), names())
    return a

def columns_small():
    """The same menus in a small window and in the dark."""
    a = App('columns_small'); top = Headers(a); names, box, header_menu = top.names, top.box, top.menu
    a.do('resize 720 480', 'wait 600'); header_menu()
    a.do('click role:menuitem label:"Select columns…"', 'wait 600', 'click role:button label:Cancel', 'wait 400')
    check('Cancel closes the dialog', not a.labels('role:checkbox')); x = box('Name')[0], box('CPU')[0]
    a.do('scroll role:columnheader label:CPU -150 0', 'wait 500'); y = box('Name')[0], box('CPU')[0]
    check('Name stays when the others scroll', x[0] == y[0] and y[1] < x[1] - 50, (x, y)); a.shot('columns-scrolled')
    a.go('Details'); header_menu(); a.shot('columns-menu-small'); a.do('click role:menuitem label:"Select columns…"', 'wait 600'); a.shot('columns-dialog-small')
    a.do('scroll role:checkbox label:"User name" 0 -2000', 'wait 500'); a.shot('columns-dialog-small-end')
    a.do('click role:checkbox label:"Command line"', 'wait 300', 'click role:button label:Apply', 'wait 600', 'resize 1360 900', 'wait 600')
    check('the last column can be reached in a small window', 'Command line' not in names(), names())
    header_menu(); a.do('click role:menuitem label:"Reset columns"', 'wait 600')
    check('reset', names()[:4] == ['Name', 'PID', 'Status', 'User name'], names())
    a.go('Settings'); a.choose('Theme: Light', 'Dark'); a.go('Details'); header_menu(); a.shot('columns-menu-dark')
    a.do('click role:menuitem label:"Select columns…"', 'wait 600'); a.shot('columns-dialog-dark')
    return a

def as_admin(a, n):
    a.go('Processes'); a.do('key ctrl-n', 'wait 400', f'type "sleep {n}"', 'click role:checkbox label:"Run with administrator rights"', 'wait 300')
    a.shot('new-task-admin'); a.do('click role:button label:Run', 'wait 3000')
    left = a.labels('role:checkbox'); check('dialog closes', not left, left)
    return subprocess.run(['pgrep', '-fx', f'sleep {n}'], capture_output=True, text=True).stdout.split()

def settings():
    x = scoped(44001); a = App('settings'); a.go('Settings')
    a.shot('settings')
    entry = a.cfg + '/data/applications/task-manager.desktop'; menu = 'click role:switch label:"Show in the application menu"'
    a.do(menu, 'wait 600'); check('menu entry added', os.path.exists(entry))
    if os.path.exists(entry):
        r = subprocess.run(['desktop-file-validate', entry], capture_output=True, text=True); check('menu entry is valid', r.returncode == 0, r.stdout)
    a.do(menu, 'wait 600'); check('menu entry removed', not os.path.exists(entry))
    a.choose('Update speed: Normal', 'High (every 0.5 seconds)'); check('speed', a.settings()['speed'] == 0)
    a.do('click label:"Default start page: Processes"', 'wait 400', 'click role:menuitem label:Services', 'wait 500')
    check('start page', a.settings()['start_page'] == 'Services')
    a.choose('Theme: Light', 'Dark'); check('theme', a.settings()['appearance'] == 2)
    a.do('scroll 700 500 0 -500', 'wait 500'); a.shot('settings-end'); a.do('scroll 700 500 0 -2000', 'wait 500'); a.shot('settings-keys'); a.do('scroll 700 500 0 2000', 'wait 300', 'scroll 700 500 0 -570', 'wait 500')
    for name in ('Show kernel processes', 'Ask before ending a task', 'Ask before Efficiency mode'): a.do(f'click role:switch label:"{name}"', 'wait 300')
    check('switches', (a.settings()['show_kernel'], a.settings()['ask_to_end'], a.settings()['ask_efficiency']) == (False, True, False), a.settings())
    a.go('Details'); a.search('kthreadd'); check('kernel hidden', not any(r['label'].startswith('kthreadd,') for r in a.rows()))
    a.go('Processes'); a.search('44001'); end = ('click role:cell label:sleep', 'wait 300', 'click role:button label:"End task"', 'wait 800')
    a.do(*end); check('asks before ending', x.poll() is None); a.do('click role:button label:Cancel', 'wait 500'); check('Cancel keeps it', x.poll() is None)
    a.go('Settings'); a.do('click label:"Reset to defaults"', 'wait 700'); s = a.settings()
    check('reset', (s['appearance'], s['speed'], s['start_page'], s['show_kernel'], s['ask_to_end'], s['ask_efficiency']) == (0, 1, 'Processes', True, False, True), s)
    a.go('Processes'); a.do(*end); check('ends at once again', x.poll() is not None)
    return a

SWITCH = 'click role:switch label:"Start with admin rights"'
RETRY = 'Enter password…'
DOWN = ('scroll 700 500 0 -500', 'wait 500')

def accept():
    """The password is given: the helper runs, though without root here."""
    a = App('accept', page='Settings', pkexec='accept'); a.do(*DOWN)
    a.do(SWITCH, 'wait 3500'); check('helper runs', len(a.children()) == 1); check('nothing to retry', not a.labels(f'label:"{RETRY}"')); a.shot('admin')
    a.do(SWITCH, 'wait 1800'); check('switched off, helper gone', not a.children())
    a.do(SWITCH, 'wait 3500'); h = a.children(); check('on again', len(h) == 1, h)
    os.kill(int(h[0]), 9); a.do('wait 2800'); check('survives losing the helper', len(a.labels(f'label:"{RETRY}"')) == 1)
    a.do(f'click label:"{RETRY}"', 'wait 3500'); h = a.children(); check('retry works', len(h) == 1, h)
    t = as_admin(a, 82001); check('task runs as administrator', len(t) == 1, t)
    a.proc.kill(); a.proc.wait(); time.sleep(.6); check('administrator task outlives the window', bool(t) and os.path.exists('/proc/' + t[0]))
    check('helper ends with the window', not os.path.exists('/proc/' + h[0]))
    return a

def refuse():
    a = App('refuse', page='Settings', pkexec='refuse'); a.do(*DOWN)
    a.do(SWITCH, 'wait 2500'); check('setting kept', a.settings()['admin']); check('can retry', len(a.labels(f'label:"{RETRY}"')) == 1)
    check('no helper', not a.children()); a.shot('admin-refused')
    y = start('sleep', '84001'); a.go('Details'); a.search(str(y.pid)); a.menu('sleep', 'Create memory dump…')
    a.do('click role:button label:Create', 'wait 2500'); a.shot('dump-refused'); check('refused password dumps nothing', not glob.glob(f'/var/tmp/*-{y.pid}-*.core')); a.search('')
    t = as_admin(a, 83001); check('refused password runs nothing', not t, t); a.shot('new-task-refused')
    return a

def press(a, start, button=''):
    """Presses the card on Performance whose label starts so."""
    # Labels carry live figures, so read one and press it at once.
    for _ in range(4):
        found = [l for l in a.labels('role:button') if l.startswith(start)]
        if not found: return False
        if a.do(f'click role:button label:"{found[0]}" {button}', 'wait 400', quiet=True)['ok']: return True

def performance():
    """The Performance page's menu, what it copies, and photographs of every device."""
    a = App('performance', page='Performance')
    def pick(item): a.do('click role:button label:"More performance options"', 'wait 400', f'click role:menuitem label:"{item}"', 'wait 700')
    def copied(card):
        # By right click, which also opens the card: the message about the last copy may cover the page's button.
        press(a, card, 'right'); a.do('click role:menuitem label:Copy', 'wait 400', 'key ctrl-f', 'key ctrl-a', 'key ctrl-v', 'wait 500')
        text = ' '.join(e.get('value') or '' for e in a.do('find label:Search', quiet=True).get('elements', [])); a.search('')
        check('Copy is about the card ' + card, text.startswith(card), text[:40]); return text
    pick('Show kernel times'); check('kernel times are saved', a.settings()['kernel_times'])
    t = copied('CPU'); check('Copy has the processor', 'Logical processors:' in t and 'Kernel time:' in t, t)
    base = '/sys/devices/system/cpu/cpu0/cpufreq/base_frequency'
    if os.path.exists(base): check('base speed', f'Base speed: {int(open(base).read()) / 1e6:.2f} GHz' in t, t)
    a.do('wait 4000'); a.shot('perf-kernel-cores'); pick('Show logical processors'); a.do('wait 2500'); a.shot('perf-kernel'); pick('Show logical processors')
    t = copied('Memory'); check('Copy has the composition', 'Composition: In use' in t and 'Standby' in t, t); a.shot('perf-memory')
    if press(a, 'Disk ('): press(a, 'CPU'); t = copied('Disk ('); check('disk figures', 'System disk: ' in t and 'Swap: ' in t and 'Formatted: ' in t, t); a.shot('perf-disk')
    else: note('no disk here')
    if press(a, 'Wi-Fi'):
        t = copied('Wi-Fi'); check('adapter', 'Adapter name: ' in t and 'Connection type: ' in t, 'figures missing'); a.shot('perf-wifi')
    else: note('no Wi-Fi here')
    a.do('wait 3000'); pick('Show small graphs'); check('hidden graphs are saved', a.settings()['small_graphs'] is False); a.shot('perf-no-graphs')
    return a

def performance_dark():
    a = App('performance_dark', page='Performance', appearance=2, kernel_times=True, size='1360x800')
    for start, name in (('Memory', 'memory'), ('Disk (', 'disk'), ('Wi-Fi', 'wifi')):
        if press(a, start): a.shot(f'perf-{name}-dark')
        else: note('no', start, 'here')
    if press(a, 'GPU'): a.shot('perf-gpu-dark')
    a.do('click role:button label:"More performance options"', 'wait 500'); a.shot('perf-menu-dark'); a.do('key escape', 'wait 300')
    a.do('click role:button label:"Pause updates"', 'wait 500'); press(a, 'Memory')
    chosen = [e['label'] for e in a.do('find role:button', quiet=True)['elements'] if e.get('selected')]
    check('cards work while paused', any(l.startswith('Memory, ') for l in chosen), chosen)
    a.do('click role:button label:"Resume updates"', 'resize 720 480', 'wait 500'); press(a, 'Wi-Fi'); a.shot('perf-small-wifi')
    press(a, 'Memory'); a.shot('perf-small-memory'); a.do('scroll 500 300 0 -330', 'wait 1500'); a.shot('perf-small-composition')
    return a

def hardware():
    """Memory modules, the GPU's engines and memory, and the table of network adapters."""
    a = App('hardware', page='Performance')
    def pasted():
        a.do('key ctrl-f', 'key ctrl-a', 'key ctrl-v', 'wait 500')
        text = ' '.join(e.get('value') or '' for e in a.do('find label:Search', quiet=True).get('elements', [])); a.search(''); return text
    def copied(card): press(a, card, 'right'); a.do('click role:menuitem label:Copy', 'wait 400'); return pasted()
    dmi = '/run/udev/data/+dmi:id'; dmi = open(dmi).read() if os.path.exists(dmi) else ''
    t = copied('Memory'); a.shot('perf-modules')
    if '_CONFIGURED_SPEED_MTS=' in dmi: check('memory modules', all(f'{n}: ' in t for n in ('Speed', 'Slots used', 'Hardware reserved')), t)
    else: note('the firmware tells nothing about memory here')
    if press(a, 'GPU'):
        t = copied('GPU'); check('GPU figures', all(f'{n}: ' in t for n in ('Shared GPU memory', 'Kernel driver', 'Physical location')), t)
        a.do('wait 2000'); a.shot('perf-gpu'); a.do('resize 720 480', 'wait 500'); a.shot('perf-small-gpu'); a.do('resize 1360 900', 'wait 500')
    else: note('no GPU here')
    nets = [n for n in os.listdir('/sys/class/net') if os.path.exists(f'/sys/class/net/{n}/device')]
    a.do('click role:button label:"More performance options"', 'wait 400')
    if not nets: note('no adapter here'); return a
    a.do('click role:menuitem label:"View network details"', 'wait 400'); a.shot('network-details')
    a.do('click role:button label:Copy', 'wait 400', 'key escape', 'wait 500'); t = pasted()
    check('network details', all(n in t for n in nets) and 'Packets received' in t, t[:300])
    return a

def made_up(name, user=0, **more):
    """The variables for a computer with cards this one lacks: next to its own GPU an AMD and an NVIDIA card and an Intel NPU.
    Linux's folders are imitated under `target/check`, NVIDIA's library by `nvml.c`. Also returns the folder of the devices."""
    base = f'{OUT}/made-up-{name}'; shutil.rmtree(base, ignore_errors=True); devices = base + '/sys/devices/'
    def put(file, text): os.makedirs(os.path.dirname(file), exist_ok=True); open(file, 'w').write(text)
    def device(slot, driver, link, files):
        for n, v in files.items(): put(f'{devices}{slot}/{n}', str(v))
        os.symlink('/drivers/' + driver, f'{devices}{slot}/driver'); os.makedirs(os.path.dirname(f'{base}/sys/{link}'), exist_ok=True)
        os.symlink(devices + slot, f'{base}/sys/{link}')
    os.makedirs(base + '/sys/class/drm')
    for n in os.listdir('/sys/class/drm'):
        if n[4:].isdigit() and n.startswith('card'): os.symlink('/sys/class/drm/' + n, f'{base}/sys/class/drm/{n}')
    awake = {'power/runtime_status': 'active', 'power/control': 'on'}
    device('0000:9a:00.0', 'amdgpu', 'class/drm/card90/device', {**awake, 'drm/renderD190/dev': '', 'gpu_busy_percent': 64, 'hwmon/hwmon9/temp1_input': 61000,
           'mem_info_vram_used': 3 << 30, 'mem_info_vram_total': 16 << 30, 'mem_info_gtt_used': 200 << 20, 'mem_info_gtt_total': 8 << 30})
    device('0000:99:00.0', 'nvidia', 'bus/pci/drivers/nvidia/0000:99:00.0', awake); put(base + '/sys/module/nvidia/version', '620.85.02\n')
    device('0000:98:0b.0', 'intel_vpu', 'class/accel/accel0/device', {'npu_busy_time_us': 0, 'npu_memory_utilization': 300 << 20, 'npu_current_frequency_mhz': 1400})
    put(base + '/bin/lspci', """#!/bin/sh
case "$2" in
  0000:9a:*) echo "9a:00.0 VGA compatible controller: Advanced Micro Devices, Inc. [AMD/ATI] Navi 32 [Radeon RX 7800 XT]";;
  0000:99:*) echo "99:00.0 3D controller: NVIDIA Corporation AD107M [GeForce RTX 4060 Max-Q / Mobile]";;
  0000:98:*) echo "98:0b.0 Processing accelerators: Intel Corporation Meteor Lake NPU";;
  *) exec /usr/bin/lspci "$@";;
esac
"""); os.chmod(base + '/bin/lspci', 0o755)
    subprocess.run(['cc', '-shared', '-fPIC', '-w', '-o', base + '/libnvidia-ml.so.1', HERE + '/nvml.c'], check=True)
    def work():
        """The NPU is busy for 40 % of the time."""
        begin = time.time()
        while True:
            file = devices + '0000:98:0b.0/npu_busy_time_us'
            open(file + '.new', 'w').write(str(int((time.time() - begin) * 400000))); os.rename(file + '.new', file); time.sleep(.1)
    threading.Thread(target=work, daemon=True).start()
    return devices, dict(TASK_MANAGER_SYS=base + '/sys', LD_LIBRARY_PATH=base, FAKE_NVML_LOG=base + '/log', FAKE_NVML_PID=str(user), **more), base + '/bin'

def cards():
    """Several graphics cards, one with NVIDIA's driver, and an NPU."""
    x = start('sleep', '97001'); devices, env, path = made_up('cards', x.pid)
    a = App('cards', page='Performance', env=env, path=path); a.do('wait 1500')
    own = len([n for n in os.listdir('/sys/class/drm') if n.startswith('card') and n[4:].isdigit()])
    nvidia, amd = f'GPU {own}, ', f'GPU {own + 1}, '
    listed = [l for l in a.labels('role:button') if l.startswith(('GPU ', 'NPU'))]; check('all cards are listed', len(listed) == own + 3, listed)
    def copied(card):
        press(a, card); press(a, card, 'right'); a.do('click role:menuitem label:Copy', 'wait 400', 'key ctrl-f', 'key ctrl-a', 'key ctrl-v', 'wait 500')
        text = ' '.join(e.get('value') or '' for e in a.do('find label:Search', quiet=True).get('elements', [])); a.search(''); return text
    def has(name, text, *parts): check(name, all(p in text for p in parts), text)
    has('NVIDIA card', copied(nvidia), 'GeForce RTX 4060', 'Utilization: 37%', 'Speed: 1815 MHz', 'Dedicated GPU memory: 2.0 GB / 8.0 GB', '3D and compute: 37%',
        'Video encode: 12%', 'Temperature: 54°C', 'Driver version: 620.85.02', 'PCI bus 153'); a.do('wait 1500'); a.shot('cards-nvidia')
    has('AMD card', copied(amd), 'Radeon RX 7800', 'Utilization: 64%', 'Dedicated GPU memory: 3.0 GB / 16.0 GB', 'Shared GPU memory: 200', 'Temperature: 61°C'); a.shot('cards-amd')
    t = copied('NPU, '); usage = t.split('Utilization: ')[-1].split('%')[0]; a.shot('cards-npu')
    has('NPU', t, 'Meteor Lake NPU', 'Speed: 1400 MHz', 'NPU memory: 300'); check('NPU use', usage.replace('.', '').isdigit() and 30 <= float(usage) <= 50, t)
    if own: check('its own GPU is still there', 'Kernel driver: ' in (t := copied('GPU 0, ')) and 'RTX' not in t, t)
    a.go('Processes'); a.do('click role:columnheader label:PID right', 'wait 400', 'click role:menuitem label:"GPU engine"', 'wait 600'); a.search('sleep 97001')
    rows = [r['label'] for r in a.rows()]; check('the process that uses it', any(f'GPU {own} · 3D and compute' in r and '30%' in r for r in rows), rows); a.shot('cards-process'); a.search('')
    a.go('Performance'); press(a, nvidia)
    def asked(): return open(env['FAKE_NVML_LOG']).read().split('\n')
    open(devices + '0000:99:00.0/power/runtime_status', 'w').write('suspended'); a.do('wait 2500'); n = len(asked())
    a.do('wait 2500'); check('a sleeping card is left alone', len(asked()) == n and asked()[-2] == 'shutdown', asked()[-4:]); a.shot('cards-asleep')
    open(devices + '0000:99:00.0/power/runtime_status', 'w').write('active'); a.do('wait 2500'); has('it is back', copied(nvidia), 'Utilization: 37%')
    return a

def cards_dark():
    """The same cards on a small, dark window in Azerbaijani, while NVIDIA's library doesn't answer."""
    _, env, path = made_up('cards_dark', FAKE_NVML_FAILS='1')
    a = App('cards_dark', page='Performance', appearance=2, language='az', env=env, path=path); a.do('wait 1500')
    silent = next((l for l in a.labels('role:button') if l.startswith('GPU ') and ', –, ' in l), ''); check('a card without figures', silent != '', a.labels('role:button'))
    press(a, silent.split(',')[0] + ','); a.shot('cards-silent-dark'); press(a, 'NPU, '); a.do('wait 1500'); a.shot('cards-npu-dark')
    a.do('resize 720 480', 'wait 500'); a.shot('cards-npu-small'); untranslated(a); return a

def summary():
    """The small window that shows only a chart."""
    a = App('summary', page='Performance', size=None)
    size, main = a.settings().get('size'), set(windows())
    def target(ix): a.do(f"target {a.do('windows')['windows'][ix]['id']}", 'wait 300')
    def small(): return next((w for w in windows() if w not in main), None)
    def pick(item): a.do('click role:button label:"More performance options"', 'wait 400', f'click role:menuitem label:"{item}"', 'wait 1500')
    press(a, 'Memory'); pick('Graph summary view')
    for _ in range(100):
        if small(): break
        time.sleep(.1)
    check('a second window', small() is not None)
    a.do('wait 2500'); photo(f'{OUT}/shots/summary.png', small())
    pick('Graph summary view'); check('only one of them', len(windows()) == len(main) + 1, windows())
    target(1); a.do('click 200 150 right', 'wait 500'); photo(f'{OUT}/shots/summary-menu.png', small())
    a.do('click role:menuitem label:CPU', 'wait 700'); photo(f'{OUT}/shots/summary-cpu.png', small())
    a.do('click 200 150 count=2'); time.sleep(1); check('a double click closes it', small() is None)
    target(0)
    chosen = [e['label'] for e in a.do('find role:button', quiet=True)['elements'] if e.get('selected')]
    check('its device is on the page', any(l.startswith('CPU, ') for l in chosen), chosen)
    check('the saved size stays', a.settings().get('size') == size, a.settings())
    pick('Graph summary view'); check('it opens again', small() is not None)
    a.do('click role:button label:Close', quiet=True)
    try: a.proc.wait(5)
    except subprocess.TimeoutExpired: pass
    check('closing the program closes both', a.proc.poll() == 0, a.proc.poll())
    a.close()

def renderer():
    """OpenGL is loaded only when Vulkan won't do, and then draws every window as before."""
    mesa_gl = lambda a: 'libgallium' in open(f'/proc/{a.proc.pid}/maps').read()
    # A loader that is pointed at no driver, as on a computer without Vulkan.
    for case, env in (('vulkan', {}), ('opengl', {'VK_DRIVER_FILES': '/nonexistent'})):
        for wayland in (False, True):
            name = f'renderer_{case}' + ('_wayland' if wayland else '')
            a = App(name, page='Performance', wayland=wayland, env=env); a.do('wait 1500')
            check(f'{name}: OpenGL only without Vulkan', mesa_gl(a) == (case == 'opengl'), mesa_gl(a))
            if not wayland: photo(f'{OUT}/shots/{name}.png')
            main = set(windows())
            a.do('click role:button label:"More performance options"', 'wait 400', 'click role:menuitem label:"Graph summary view"', 'wait 3000')
            check(f'{name}: a second window', len(a.do('windows')['windows']) == 2, a.do('windows'))
            small = [w for w in windows() if w not in main]
            if not wayland and small: photo(f'{OUT}/shots/{name}_summary.png', small[0])
            check(f'{name}: still runs', a.proc.poll() is None, a.proc.poll())
            a.close()
    return a

def opener(name, *args, platform='wayland'):
    """A program with windows, listed as an app called `name`."""
    env = dict(os.environ, QT_QPA_PLATFORM=platform, ACTIVE_LOG=f'{OUT}/active-{name}')
    p = subprocess.Popen(['systemd-run', '--user', '--scope', '-q', '--unit', f'app-{name}-{os.getpid():x}.scope', 'python3', HERE + '/window.py', *args], env=env)
    started.append(p); return p
def kwin(path, method, *args):
    r = subprocess.run(['busctl', '--user', '--json=short', 'call', 'org.kde.KWin', path, method.rsplit('.', 1)[0], method.rsplit('.', 1)[1], *args], capture_output=True, text=True)
    return json.loads(r.stdout)['data'] if r.returncode == 0 else r.stderr
def script_of(pid): return kwin('/Scripting', 'org.kde.kwin.Scripting.isScriptLoaded', 's', f'task-manager-{pid}') == [True]
def info(title):
    """What KWin says about a window, on X11 and Wayland alike."""
    found = [m for m in kwin('/WindowsRunner', 'org.kde.krunner1.Match', 's', title)[0] if m[1] == title]
    return {k: v['data'] for k, v in kwin('/KWin', 'org.kde.KWin.getWindowInfo', 's', found[0][0].split('_', 1)[1])[0].items()} if found else {}
def in_front(name): return open(f'{OUT}/active-{name}').read()

def desktop():
    """The windows of apps, bringing them forward, and the ones that don't respond."""
    p = opener('tmteatime', 'Tea list', 'Cake list'); a = App('desktop'); a.do('wait 1500'); a.search('tmteatime')
    def row(name): return next((r['label'] for r in a.rows() if r['label'].split(', ')[0] == name), '')
    a.do('click label:"Expand tmteatime"', 'wait 500'); check('windows under their app', bool(row('Tea list') and row('Cake list')), a.rows()); a.shot('windows')
    a.do('click role:cell label:"Tea list" right', 'wait 400'); found = a.labels('role:menuitem'); a.shot('windows-menu'); a.do('key escape', 'wait 300')
    check('menu of a window', found == ['Switch to', 'Minimize', 'Maximize', 'Go to details'], found)
    a.menu('"Tea list"', 'Minimize'); a.do('wait 1500'); check('Minimize', info('Tea list')['minimized'] and 'Minimized' in row('Tea list'), row('Tea list'))
    a.menu('"Tea list"', 'Switch to'); a.do('wait 700'); check('Switch to', in_front('tmteatime') == 'Tea list' and not info('Tea list')['minimized'], in_front('tmteatime'))
    check('the window stays without Minimize on use', not info('Task Manager')['minimized'])
    a.menu('"Cake list"', 'Maximize'); a.do('wait 700'); i = info('Cake list'); check('Maximize', i['maximizeHorizontal'] and i['maximizeVertical'], i)
    x = opener('tmoldtea', 'Old list', platform='xcb'); a.do('wait 2500'); a.search('Old list'); check('a window of X11', bool(row('Old list'))); a.menu('"Old list"', 'Minimize'); a.do('wait 700'); check('Minimize on X11', info('Old list')['minimized']); x.kill(); x.wait()
    a.search('Cake'); check('search finds a title', bool(row('tmteatime') and row('Cake list')) and not row('Tea list')); a.search('tmteatime')
    p.send_signal(signal.SIGUSR1)
    a.do('wait 500'); a.menu('"Tea list"', 'Switch to'); a.do('wait 5000')  # KWin asks a Wayland window when somebody turns to it
    check('Not responding', 'Not responding' in row('tmteatime'), row('tmteatime')); a.shot('not-responding')
    a.go('Settings'); a.do('click role:switch label:"Always on top"', 'wait 700'); check('Always on top', info('Task Manager')['keepAbove'] and a.settings()['always_on_top']); a.shot('settings-top')
    a.do('click role:switch label:"Always on top"', 'wait 700'); check('and off again', not info('Task Manager')['keepAbove'])
    pid = a.proc.pid; check('script in KWin', script_of(pid)); a.do('click role:button label:Close', quiet=True); a.proc.wait(5); check('closing takes it out', not script_of(pid))
    check('no file is left', not glob.glob(os.environ.get('XDG_RUNTIME_DIR', '/nowhere') + f'/task-manager-{pid}.*'))

def desktop_wayland():
    """The same on Wayland, where other programs are out of reach, with the settings for it on from the start."""
    opener('tmteapot', 'Pot list'); a = App('desktop_wayland', wayland=True, appearance=2, always_on_top=True, minimize_on_use=True, size='720x480'); a.do('wait 1500')
    check('on top from the start', info('Task Manager').get('keepAbove'), info('Task Manager'))
    opener('tmpassword', '--id', 'org.kde.polkit-kde-authentication-agent-1', 'Secret'); time.sleep(2.5); check('a password dialog comes in front', info('Secret').get('keepAbove'), info('Secret'))
    a.search('tmteapot'); a.menu('tmteapot', 'Switch to'); a.do('wait 700', quiet=True); check('Minimize on use', info('Task Manager')['minimized'] and not info('Pot list')['minimized'])
    pid = a.proc.pid; check('script in KWin', script_of(pid)); a.proc.kill(); a.proc.wait()
    for _ in range(20):
        if not script_of(pid): break
        time.sleep(1)
    check('it goes by itself after a crash', not script_of(pid))

def desktop_dark():
    a = App('desktop_dark', appearance=2, size='720x480'); opener('tmteacup', 'Cup list', 'A title that is far too long for the first column of such a small window'); a.do('wait 2500'); a.search('tmteacup')
    a.do('click label:"Expand tmteacup"', 'wait 500', 'click role:cell label:"Cup list"', 'wait 300'); a.shot('windows-small-dark')
    a.do('click role:button label:"More commands for the selected row"', 'wait 500'); a.shot('windows-menu-small-dark'); a.do('key escape', 'wait 300'); a.go('Settings'); a.shot('settings-small-dark'); a.close()
    # Without a session bus KWin is out of reach, as on another desktop.
    a = App('desktop_dark', page='Settings', bus='unix:path=/nonexistent'); a.do('wait 5000'); a.shot('settings-no-kwin')
    off = [e.get('disabled') for n in ('Always on top', 'Minimize on use') for e in a.do(f'find role:switch label:"{n}"')['elements']]
    check('off without KWin', off == [True, True], off)
    a.do('click label:"Update speed when minimized: Every 30 seconds"', 'wait 500', quiet=True); found = a.labels('role:menuitem')
    check('no speed to choose without KWin', not found, found)
    return a

def bus(service, path, *args):
    r = subprocess.run(['busctl', '--user', '--json=short', args[0], service, path, *args[1:]], capture_output=True, text=True)
    return json.loads(r.stdout)['data'] if r.returncode == 0 and r.stdout.strip() else None
WATCHER = 'org.kde.StatusNotifierWatcher'
def panel():
    p = start('python3', HERE + '/tray.py'); time.sleep(1.5); return p
def icons(): return bus(WATCHER, '/StatusNotifierWatcher', 'get-property', WATCHER, 'RegisteredStatusNotifierItems')
def icon(name): return bus(icons()[0], '/StatusNotifierItem', 'get-property', 'org.kde.StatusNotifierItem', name)
def click_icon(): bus(icons()[0], '/StatusNotifierItem', 'call', 'org.kde.StatusNotifierItem', 'Activate', 'ii', '0', '0')
def own_window(title='Task Manager'):
    """Asks by the window's id, as one that is hidden can't be searched for."""
    found = [m for m in kwin('/WindowsRunner', 'org.kde.krunner1.Match', 's', title)[0] if m[1] == title][0][0].split('_', 1)[1]
    return lambda: {k: v['data'] for k, v in kwin('/KWin', 'org.kde.KWin.getWindowInfo', 's', found)[0].items()}
def minimize():
    """The one in front. The title bar has no button for it in the invisible desktop."""
    bus('org.kde.kglobalaccel', '/component/kwin', 'call', 'org.kde.kglobalaccel.Component', 'invokeShortcut', 's', 'Window Minimize'); time.sleep(.9)
def hidden(i): return i['minimized'] and i['skipTaskbar'] and i['skipSwitcher'] and i['skipPager']
def shown(i): return not i['minimized'] and not i['skipTaskbar'] and not i['skipSwitcher'] and not i['skipPager']

def minimized():
    """Fewer samples while every window is minimized, by what the program reads."""
    panel(); a = App('minimized', page='Performance', hide_minimized=True); a.do('wait 2000'); look = own_window()
    def reads(seconds=5):
        def total(): return int(open(f'/proc/{a.proc.pid}/io').read().split()[1])
        before = total(); time.sleep(seconds); return total() - before
    # The least of three: what is read once after a start would pass for samples.
    usual = min(reads() for _ in range(3)); check('samples while open', usual > 100_000, usual)
    minimize(); time.sleep(2); slow = reads(); check('rarely while minimized', hidden(look()) and slow < usual / 4, (slow, usual))
    click_icon(); time.sleep(1); back = reads(); check('as before once it is back', back > usual / 2, (back, usual))
    a.go('Settings'); a.choose('Update speed when minimized: Every 30 seconds', 'Same as when open'); check('the choice is saved', a.settings()['minimized_speed'] == 0, a.settings())
    a.shot('settings-minimized'); minimize(); time.sleep(2); same = reads(); check('the same speed if chosen', same > usual / 4, (same, usual))
    click_icon(); time.sleep(1); a.choose('Update speed when minimized: Same as when open', 'Every 30 seconds'); a.go('Performance')
    a.do('click role:button label:"More performance options"', 'wait 400', 'click role:menuitem label:"Graph summary view"', 'wait 2500'); click_icon(); time.sleep(1)
    minimize(); time.sleep(2); summary = reads(); check('the small window keeps the speed', hidden(look()) and summary > usual / 2, (summary, usual))
    return a

def tray():
    """The icon in the system tray, and hiding the window behind it."""
    p = panel(); a = App('tray', page='Settings'); a.do('wait 1500'); check('one icon', len(icons() or []) == 1, icons())
    sizes = icon('IconPixmap'); check('its sizes', [(w, h, len(d)) for w, h, d in sizes] == [(n, n, n * n * 4) for n in (22, 32, 64)])
    w, h, d = sizes[-1]; ppm = bytes(v for i in range(0, len(d), 4) for v in (*d[i + 1:i + 4], d[i]))
    subprocess.run(['magick', '-size', f'{w}x{h}', '-depth', '8', 'rgba:-', '-scale', '400%', f'{OUT}/shots/tray-icon.png'], input=ppm)
    about = icon('ToolTip'); check('its tooltip', about[2] == 'Task Manager' and 'CPU' in about[3] and 'Memory' in about[3], about)
    menu = json.dumps(bus(icons()[0], '/MenuBar', 'call', 'com.canonical.dbusmenu', 'GetLayout', 'iias', '--', '0', '-1', '0')); check('its menu', 'Open Task Manager' in menu and 'Close Task Manager' in menu, menu)
    look = own_window(); a.do('scroll 700 500 0 -300', 'wait 500'); a.shot('settings-tray')
    minimize(); i = look(); check('usually it stays in the taskbar', i['minimized'] and not i['skipTaskbar'], i)
    click_icon(); time.sleep(1); check('a click on the icon opens it', shown(look()), look())
    a.do('click role:switch label:"Hide when minimized"', 'wait 600'); check('the choice is saved', a.settings()['hide_minimized'])
    minimize(); check('hidden when minimized', hidden(look()), look())
    click_icon(); time.sleep(1); check('and back from the icon', shown(look()), look())
    minimize(); code = a.launch_again(); time.sleep(1); check('and back when opened again', code == 0 and shown(look()), (code, look()))
    minimize(); p.kill(); p.wait(); time.sleep(1.5)
    i = look(); check('in the taskbar again without a tray', i['minimized'] and not i['skipTaskbar'], i)
    p = panel(); check('the icon comes back with the panel', len(icons() or []) == 1, icons()); check('and hides the window again', hidden(look()), look())
    click_icon(); time.sleep(1)
    a.do('click role:switch label:"Show in the system tray"', 'wait 900'); gone = a.do('find role:switch label:"Show in the system tray"')['elements'][0]
    check('switched off, the icon is gone', icon('Title') is None, gone); minimize(); i = look(); check('then nothing hides it', i['minimized'] and not i['skipTaskbar'], i)
    a.launch_again(); time.sleep(1); a.do('click role:switch label:"Show in the system tray"', 'wait 1500')
    name = icons()[-1]; bus(name, '/MenuBar', 'call', 'com.canonical.dbusmenu', 'Event', 'isvu', '3', 'clicked', 's', '', '0')
    try: a.proc.wait(5)
    except subprocess.TimeoutExpired: pass
    check('Close in its menu', a.proc.poll() == 0, a.proc.poll()); a.close()

def tray_wayland():
    """The same on Wayland in the dark, on from the start; and a desktop without a tray."""
    panel(); a = App('tray_wayland', wayland=True, appearance=2, hide_minimized=True, page='Performance'); a.do('wait 1500'); look = own_window()
    a.do('click role:button label:"More performance options"', 'wait 400', 'click role:menuitem label:"Graph summary view"', 'wait 2500'); small = info('Graph summary'); click_icon(); time.sleep(.7)
    minimize(); check('hidden on Wayland', hidden(look()), look()); check('the small window stays', bool(small) and not info('Graph summary')['minimized'])
    click_icon(); time.sleep(1); check('and back', shown(look()), look()); a.close()
    for p in started: p.kill(); p.wait()
    a = App('tray_wayland', page='Settings', appearance=2, size='720x480'); a.do('wait 1500'); off = a.do('find role:switch label:"Hide when minimized"')['elements'][0]
    check('no hiding without a tray', off.get('disabled'), off); a.do('scroll 500 300 0 -520', 'wait 500'); a.shot('settings-no-tray'); return a

def shortcut():
    """Ctrl+Shift+Esc. `run.sh` gives this one's KWin, which keeps shortcuts, the folders of the program."""
    ACCEL, KEY = 'org.kde.kglobalaccel', ('4', '117440512', '0', '0', '0'); entry = os.environ['XDG_DATA_HOME'] + '/applications/task-manager-shortcut.desktop'
    def accel(*args): return bus(ACCEL, '/kglobalaccel', 'call', 'org.kde.KGlobalAccel', *args)
    def owner(): return [i[2] for i in accel('globalShortcutsByKey', '(ai)(i)', *KEY, '0')[0]]
    def opened(): return [int(p) for p in subprocess.run(['pgrep', '-x', 'task-manager'], capture_output=True, text=True).stdout.split() if f'XDG_CONFIG_HOME={a.cfg}\0' in open(f'/proc/{p}/environ').read()]
    def press_keys(): bus(ACCEL, '/component/task_manager_shortcut_desktop', 'call', ACCEL + '.Component', 'invokeShortcut', 's', '_launch')
    a = App('shortcut', page='Settings', wayland=True); a.do('wait 1200'); click = 'click role:switch label:"Open with Ctrl+Shift+Esc"'
    other = ('as', '4', 'otherprogram', 'open', 'Other program', 'Open it'); accel('doRegister', *other); accel('setForeignShortcutKeys', 'asa(ai)', *other[1:], '1', *KEY)
    a.do(click, 'wait 1200'); check('takes nothing from another program', owner() == ['otherprogram'] and not os.path.exists(entry), owner())
    accel('unregister', 'ss', 'otherprogram', 'open'); a.do(click, 'wait 1500'); check('KDE has the shortcut', owner() == ['task-manager-shortcut.desktop'], owner())
    r = subprocess.run(['desktop-file-validate', entry], capture_output=True, text=True); check('its entry is valid', r.returncode == 0, r.stdout)
    look = own_window(); minimize(); press_keys(); time.sleep(3); check('brings the window forward', shown(look()) and opened() == [a.proc.pid], (look(), opened()))
    a.close(); press_keys(); time.sleep(4); new = opened(); check('opens the program', len(new) == 1, new)
    for p in new: os.kill(p, signal.SIGTERM)
    time.sleep(1); a = App('shortcut', page='Settings', wayland=True, keep=True); a.do('wait 1200', click, 'wait 1500')
    check('known when opened again, and off', owner() == [] and not os.path.exists(entry), owner()); return a

def foreign():
    """A process of another user that isn't one of the kernel's."""
    return next(p for p in os.listdir('/proc') if p.isdigit() and int(p) > 1 and os.path.exists(f'/proc/{p}') and os.stat(f'/proc/{p}').st_uid != os.getuid() and open(f'/proc/{p}/cmdline').read())

def resources():
    """Resource Monitor: connections, ports and files, of everything and of one program."""
    code = """import socket, sys, time
s = socket.create_server(('127.0.0.1', 0)); c = socket.create_connection(s.getsockname()); a, _ = s.accept()
f = open(sys.argv[1], 'w'); print(s.getsockname()[1], c.getsockname()[1], flush=True); time.sleep(98001)"""
    file = OUT + '/resources test'; x = subprocess.Popen(['python3', '-c', code, file], stdout=subprocess.PIPE, text=True); started.append(x)
    port, own = x.stdout.readline().split(); a = App('resources', page='Performance')
    def row(start): return next((r['label'] for r in a.rows() if f', {x.pid},' in r['label'] and start in r['label']), '')
    a.do('click role:button label:"More performance options"', 'wait 400', 'click role:menuitem label:"Open Resource Monitor"', 'wait 1500'); a.shot('resources')
    check('opens from Performance', 'Remote port' in Headers(a).names(), Headers(a).names())
    a.search(own); check('a connection', f'TCP, 127.0.0.1, {own}, 127.0.0.1, {port}, Connected' in row(f'127.0.0.1, {own}, 127'), a.rows())
    a.do('click role:tab label:"Listening ports"', 'wait 1500'); a.search(port); check('a listening port', f', {x.pid}, {port}, TCP, 127.0.0.1, This computer, ' in row(port), a.rows())
    a.search(''); a.shot('resources-ports')
    a.do('click role:tab label:"Open files"', 'wait 1500'); a.search('resources test'); check('an open file', row(file).endswith(f'{x.pid}, Write, {file}'), a.rows())
    name = row(file).split(', ')[0]; a.do(f'click role:cell label:"{name}" right', 'wait 500'); a.shot('resources-menu'); a.do('click role:menuitem label:"Open folder of this file"', 'wait 600')
    check('the folder of a file', a.opened() == OUT, a.opened())
    a.menu(f'"{name}"', 'Copy path'); a.do('key ctrl-f', 'key ctrl-a', 'key ctrl-v', 'wait 500'); found = [e.get('value') for e in a.do('find label:Search')['elements']]; check('Copy path', file in found, found)
    a.menu(f'"{name}"', 'Go to details'); a.search(str(x.pid)); chosen = [r['label'] for r in a.rows() if r.get('selected')]; check('Go to details', len(chosen) == 1 and f', {x.pid},' in chosen[0], chosen)
    a.menu(f'"{name}"', 'Connections and files'); a.do('wait 1500'); rows = [r['label'] for r in a.rows() if ', TCP, ' in r['label']]; a.shot('resources-only')
    check('only one program', len(rows) == 2 and all(f', {x.pid},' in r for r in rows), rows)
    other = foreign(); a.go('Details'); a.search(other); cell = next(r['label'] for r in a.rows() if f', {other},' in r['label']).split(', ')[0]
    a.menu(f'"{cell}"', 'Connections and files'); a.do('wait 1200', 'click role:tab label:"Open files"', 'wait 1200'); check('another user’s program shows nothing', not [r for r in a.rows() if f', {other},' in r['label']]); a.shot('resources-foreign-early'); a.shot('resources-foreign')
    a.go('Details'); a.search(str(x.pid)); a.menu(f'"{name}"', 'Connections and files'); a.do('wait 1500')
    x.kill(); x.wait(); a.do('wait 3500'); check('nothing is left of an ended one', not [r for r in a.rows() if f', {x.pid},' in r['label']], a.rows()); a.shot('resources-empty-early'); a.shot('resources-empty')
    a.do('click role:button label:"Show all programs"', 'wait 800', 'click role:tab label:"Open files"', 'wait 1500'); check('everything again', len(a.rows()) > 5)
    a.do('key ctrl-tab', 'wait 700'); check('Ctrl+Tab goes on from any tab', 'Startup impact' in Headers(a).names(), Headers(a).names()); os.remove(file)
    return a

def resources_dark():
    a = App('resources_dark', page='Connections', appearance=2, pkexec='accept', admin=True); a.do('wait 5000'); a.shot('resources-dark'); check('rows with the helper running', len(a.children()) == 1 and len(a.rows()) > 1)
    a.do('click role:tab label:"Open files"', 'wait 1500'); a.shot('resources-files-dark'); names = [r['label'] for r in a.rows()]; check('nothing is listed twice', len(names) == len(set(names)), names)
    a.do('resize 720 480', 'wait 600'); a.shot('resources-small-dark'); a.do('click role:tab label:"Listening ports"', 'wait 1200'); a.shot('resources-ports-small-dark')
    return a

# Takes one lock, then wants the other: two of these, the other way around, are stuck.
CROSS = """import fcntl, sys, time
a, b = open(sys.argv[1], 'a'), open(sys.argv[2], 'a'); fcntl.flock(a, fcntl.LOCK_EX); time.sleep(1.5); fcntl.flock(b, fcntl.LOCK_EX)"""
def waits():
    """Analyze wait chain: a deadlock of two programs, a lock left to a child, a child, and nothing."""
    one, two, left, given = (f'{OUT}/lock-{n}' for n in ('one', 'two', 'left', 'given'))
    x, y = start('python3', '-c', CROSS, one, two), start('python3', '-c', CROSS, two, one)
    keeper = start('sh', '-c', f'exec 9>"{left}"; flock 9; sleep 99001 & exec 9>&-; wait'); time.sleep(.5); z = start('flock', left, 'true')
    giver = start('python3', '-c', "import fcntl, os, sys, time\nf = open(sys.argv[1], 'a'); fcntl.flock(f, fcntl.LOCK_EX); c = os.fork()\nif c: f.close()\ntime.sleep(85)", given); time.sleep(.5); w = start('flock', given, 'true')
    time.sleep(2); heir = subprocess.run(['pgrep', '-P', str(giver.pid)], capture_output=True, text=True).stdout.strip(); child = subprocess.run(['pgrep', '-P', str(keeper.pid)], capture_output=True, text=True).stdout.strip(); a = App('waits', page='Details')
    def chain(pid, photo=None):
        a.search(str(pid)); name = next(r['label'] for r in a.rows() if f', {pid},' in r['label']).split(', ')[0]
        a.menu(f'"{name}"', 'Analyze wait chain'); a.do('wait 900')
        if photo: a.shot(photo)
        a.do('click role:button label:Copy', 'wait 400', 'key escape', 'wait 500', 'key ctrl-f', 'key ctrl-a', 'key ctrl-v', 'wait 500')
        return ' '.join(e.get('value') or '' for e in a.do('find label:Search', quiet=True).get('elements', []))
    t = chain(x.pid, 'waits-deadlock'); check('a deadlock', 'stay stuck' in t and f'(PID {y.pid})' in t and two in t and one in t, t)
    t = chain(z.pid, 'waits-lock'); check('a lock whose first owner has ended', f'(PID {child})' in t and left in t and 'Sleeping' in t and 'is waiting for another process' in t, t)
    t = chain(w.pid); check('a lock given to a child', f'(PID {heir})' in t and f'(PID {giver.pid})' not in t, t)
    t = chain(keeper.pid); check('a program and its child', f'(PID {child})' in t and 'a program it started' in t, t)
    t = chain(child); check('waiting for nobody', 'isn’t known to be waiting' in t and 'PID' in t, t)
    t = chain(foreign()); check('says what stays hidden', 'Linux doesn’t tell you' in t, t)
    for p in (child, heir):
        try: os.kill(int(p), 9)
        except (ValueError, ProcessLookupError): pass
    for f in (one, two, left, given): os.remove(f)
    return a

def waits_small():
    """The same in the dark and in a small window, and going on to a process of the chain."""
    one, two = (f'{OUT}/lock-small-{n}' for n in ('one', 'two')); x, y = start('python3', '-c', CROSS, one, two), start('python3', '-c', CROSS, two, one)
    a = App('waits_small', page='Details', appearance=2, size='720x480'); a.do('wait 1500'); a.search(str(x.pid)); a.do('click role:cell label:python3 right', 'wait 400'); a.shot('details-menu-small-dark')
    a.do('click role:menuitem label:"Analyze wait chain"', 'wait 900'); a.shot('waits-small-dark'); a.do(f'click role:button label:"Go to python3 (PID {y.pid})"', 'wait 900')
    a.search(str(y.pid)); chosen = [r['label'] for r in a.rows() if r.get('selected')]; check('goes to a process of the chain', len(chosen) == 1 and f', {y.pid},' in chosen[0], chosen)
    for f in (one, two): os.remove(f)
    return a

AZERBAIJANI = {k: v for k, v in json.load(open(ROOT + '/locales/az.json')).items() if k != v}
def english(a, where):
    """English texts that somebody forgot to look up."""
    left = [l for l in a.labels('role:button') + a.labels('role:columnheader') + a.labels('role:menuitem') + a.labels('role:switch') + a.labels('role:tab') if l in AZERBAIJANI]
    if left: check('no English on ' + where, False, left)

def untranslated(a):
    """What this build had no translation for. Texts from outside, such as a program's name, never get here."""
    missing = [l for l in open(a.log).read().split('\n') if l.startswith('No translation')]
    check('everything is translated', not missing, missing)

def button(label): return f'role:button label:"{label}"'
def this_version(): return next(l for l in open(ROOT + '/Cargo.toml') if l.startswith('version')).split('"')[1]

def updates():
    """The version in the footer: what is new in it, and in a newer release, which is offered at the start."""
    current = this_version(); old = button(f'What’s new in version {current}')
    for release in ('', current):
        a = App('updates', env={'FAKE_RELEASE': release}); a.do('wait 800'); names = a.labels('role:button')
        check(f'nothing is offered, GitHub has {release or "no answer"}', len(a.labels(old)) == 1 and 'Later' not in names, names)
        if not release:
            a.shot('version'); a.do('click ' + old, 'wait 700'); a.shot('version-changes'); names = a.labels('role:button')
            check('its changes', 'Close' in names and 'Open download page' not in names, names)
        a.close()
    a = App('updates', env={'FAKE_RELEASE': '9.8.7'}); a.do('wait 800'); new = button(f'Version 9.8.7 is available, you have {current}')
    check('offered at the start', len(a.labels(button('Later'))) == 1, a.labels('role:button')); a.shot('update-changes')
    a.do('click ' + button('Later'), 'wait 600'); check('Later closes it', not a.labels(button('Later'))); a.shot('update')
    for page in ('Performance', 'Settings'): a.go(page); check('on ' + page, len(a.labels(new)) == 1, a.labels('role:button'))
    # What Cargo built isn't replaced.
    a.do('click ' + new, 'wait 700', 'click ' + button('Open download page'), 'wait 700')
    check('opens the release', a.opened() == 'https://github.com/Sedi98/LinuxTaskManager/releases/tag/v9.8.7', a.opened())
    return a

def update_install():
    """A copy of the program from the archive replaces itself and starts again."""
    import tarfile
    # Outside of Cargo's folder, which the program knows by its mark.
    place = tempfile.mkdtemp(prefix='task-manager-check-'); program, marker = place + '/task-manager', place + '/started'
    try:
        shutil.copy(BIN, program); os.makedirs(place + '/linux-task-manager')
        with open(place + '/linux-task-manager/task-manager', 'w') as f: f.write(f'#!/bin/sh\necho "$$" > {marker}\n')
        archive = place + '/new.tar.gz'
        with tarfile.open(archive, 'w:gz') as t: t.add(place + '/linux-task-manager', 'linux-task-manager')
        shutil.rmtree(place + '/linux-task-manager'); size = os.path.getsize(program); env = {'FAKE_RELEASE': '9.8.7', 'FAKE_ARCHIVE': archive}
        a = App('update_install', program=program, env=dict(env, FAKE_SUM='0' * 64)); a.do('wait 800', 'click ' + button('Update'), 'wait 3000'); a.shot('update-damaged')
        check('a damaged file changes nothing', os.path.getsize(program) == size and sorted(os.listdir(place)) == ['new.tar.gz', 'task-manager'], os.listdir(place))
        check('and can be tried again', any('is available' in l for l in a.labels('role:button')), a.labels('role:button')); a.close()
        open(archive + '.hold', 'w').close(); a = App('update_install', program=program, env=env); a.do('wait 800', 'click ' + button('Update'), 'wait 700')
        check('says that it is installing', 'Installing version 9.8.7…' in a.labels('role:button'), a.labels('role:button')); os.remove(archive + '.hold'); a.do('wait 2000'); a.shot('update-installed')
        check('the new one is in place', os.path.getsize(program) < 1000 and sorted(os.listdir(place)) == ['new.tar.gz', 'task-manager'], os.listdir(place))
        check('it waits for the restart', a.proc.poll() is None and not os.path.exists(marker)); a.do('click ' + button('Later'), 'wait 500')
        a.do('click ' + button('Version 9.8.7 is installed'), 'wait 600', 'click ' + button('Restart'), quiet=True)
        try: a.proc.wait(8)
        except subprocess.TimeoutExpired: pass
        time.sleep(1); check('restarts as the new one', a.proc.poll() is not None and os.path.exists(marker), a.proc.poll())
        if a.proc.poll() is None: a.close()
    finally: shutil.rmtree(place)

def updates_small():
    """The longest footer in the smallest window, in the dark."""
    for code in ('az', 'fr'):
        words = json.load(open(ROOT + f'/locales/{code}.json')); a = App('updates_small', language=code, appearance=2, env={'FAKE_RELEASE': '10.20.30'}); a.do('resize 720 480', 'wait 1000')
        a.shot(f'update-small-changes-{code}'); check('its button', len(a.labels(button(words['Open download page']))) == 1, a.labels('role:button'))
        a.do('click ' + button(words['Later']), 'wait 600'); a.shot(f'update-small-{code}'); untranslated(a); a.close()

def language():
    """Another language, chosen while the program runs. Ids and what is saved stay in English."""
    x = scoped(46001); a = App('language', page='Settings'); a.go('Details'); a.search('46001'); a.go('Settings')
    a.shot('language-before'); a.choose('Language: English', 'Azərbaycanca'); s = a.settings()
    check('saved', (s['language'], s['start_page']) == ('az', 'Settings'), s)
    check('Settings follows', 'Dil: Azərbaycanca' in a.labels('role:button') and 'Həmişə üstdə' in a.labels('role:switch'), a.labels('role:button')); a.shot('language-settings')
    title = subprocess.run(['xprop', '-id', windows()[0], '_NET_WM_NAME'], capture_output=True, text=True).stdout; check('the window title', 'Tapşırıq meneceri' in title, title)
    a.go('Təfərrüatlar'); heads = a.labels('role:columnheader'); check('columns', heads[:3] == ['Ad', 'PID', 'Vəziyyət'], heads)
    row = next((r['label'] for r in a.rows() if r['label'].startswith('sleep,')), ''); check('cells', ', Yatır,' in row and ', Normal (0)' in row, row); a.shot('language-details')
    a.do('click role:cell label:sleep right', 'wait 400'); english(a, 'the menu'); a.shot('language-menu'); a.do('key escape', 'wait 300')
    a.do('click role:columnheader label:PID right', 'wait 400', 'click role:menuitem label:"Axınlar"', 'wait 600')
    keys = [c['key'] for c in json.load(open(a.cfg + '/task-manager/columns.json'))['Details']['columns']]; check('columns are saved by their keys', 'status' in keys and 'threads' in keys, keys)
    a.search('sleep 46001'); a.do('click role:cell label:sleep', 'wait 200', 'click role:button label:"Tapşırığı bitir"', 'wait 800'); check('commands work', x.poll() == -15, x.poll())
    a.go('Xidmətlər'); a.do('wait 1500'); a.search('ISLEYIR'.replace('S', 'Ş').replace('E', 'Ə')); found = [r['label'] for r in a.rows()]
    check('search in another alphabet', len(found) > 2 and all('İşləyir' in r for r in found), found[:3]); a.search('')
    a.go('Ayarlar'); a.do('click role:button label:"İlkin ayarlara qaytar"', 'wait 700'); check('reset follows the system', a.settings()['language'] is None, a.settings())
    a.choose('Theme: Use system setting', 'Dark'); a.choose('Language: Use system setting', 'Azərbaycanca'); untranslated(a); a.close()
    a = App('language', keep=True); check('kept for the next start', 'Proseslər' in a.labels('role:button'), a.labels('role:button')); a.shot('language-dark')
    return a

def language_tray():
    """The script inside KWin knows the main window by its title, which changes with the language."""
    panel(); a = App('language_tray', page='Settings', hide_minimized=True); a.do('wait 1500'); a.choose('Language: English', 'Azərbaycanca'); a.do('wait 1500')
    look = own_window('Tapşırıq meneceri'); minimize(); check('hidden under its new title', hidden(look()), look())
    click_icon(); time.sleep(1); check('and back', shown(look()), look())
    about = icon('ToolTip'); check('its tooltip', about[2] == 'Tapşırıq meneceri' and 'Yaddaş' in about[3], about)
    menu = json.dumps(bus(icons()[0], '/MenuBar', 'call', 'com.canonical.dbusmenu', 'GetLayout', 'iias', '--', '0', '-1', '0'), ensure_ascii=False); check('its menu', 'Tapşırıq menecerini aç' in menu, menu)
    untranslated(a); return a

def language_menu():
    """The list of languages is longer than a small window, and fonts change with the language: photos."""
    a = App('language_menu', page='Settings'); a.do('resize 720 480', 'wait 600', 'scroll 500 300 0 -200', 'wait 500')
    a.do('click label:"Language: English"', 'wait 500', 'scroll 590 330 0 -2000', 'wait 500', 'click label:"繁體中文"', 'wait 800')
    check('the last language is reached', a.settings()['language'] == 'zh-TW', a.settings()); a.shot('lang-menu-zh-TW')
    a.do('click label:"語言: 繁體中文"', 'wait 500', 'scroll 590 330 0 2000', 'wait 500', 'click label:"العربية"', 'wait 800'); a.shot('lang-menu-ar')
    untranslated(a); return a

def scripts(*codes):
    """Other alphabets, for the photos: no letter may be lost or look unlike its neighbors."""
    for code in codes:
        words = json.load(open(ROOT + f'/locales/{code}.json'))
        a = App('scripts_' + code, language=code); a.do('wait 1200'); a.shot(f'lang-{code}'); a.go(words['Performance']); a.do('wait 1200'); a.shot(f'lang-{code}-performance')
        untranslated(a); a.close()
    return a

def scripts_fallback(): return scripts('ar', 'hi', 'th')
def scripts_chosen(): return scripts('ru', 'vi', 'ja')
def scripts_long(): return scripts('uk', 'fr', 'es')

AZ = ('Proseslər', 'Performans', 'Tətbiq tarixçəsi', 'Resurs monitoru', 'Açılış tətbiqləri', 'İstifadəçilər', 'Təfərrüatlar', 'Xidmətlər', 'Ayarlar')

def language_pages():
    """Longer words must fit: every page and most dialogs in Azerbaijani."""
    a = App('language_pages', language='az')
    for n, page in enumerate(AZ): a.go(page); a.do('wait 700'); english(a, page); a.shot(f'az-{n}')
    a.do('scroll 700 500 0 -500', 'wait 400'); a.shot('az-settings-2'); a.do('scroll 700 500 0 -2000', 'wait 400'); a.shot('az-settings-3')
    a.go('Proseslər'); a.do('click role:button label:"Görünüş"', 'wait 400'); english(a, 'View'); a.shot('az-view'); a.do('key escape', 'wait 200', 'key ctrl-n', 'wait 500'); a.shot('az-new-task'); a.do('key escape', 'wait 300')
    untranslated(a); return a

def language_small():
    """The same in the smallest window, in the dark."""
    a = App('language_small', language='az', appearance=2); a.do('resize 720 480', 'wait 500')
    for n, page in enumerate(AZ): a.go(page); a.do('wait 500'); a.shot(f'az-small-{n}')
    untranslated(a); return a

def language_dialogs():
    """Questions and lists that open from menus, in Azerbaijani."""
    x = scoped(47001); a = App('language_dialogs', page='Details', language='az'); a.search('47001'); menu = 'click role:cell label:sleep right'
    for n, item in enumerate(('Məcburi bitir…', 'Prosessorları seç…', 'Gözləmə zəncirini təhlil et', 'Yaddaş dampı yarat…', 'Xüsusiyyətlər')):
        a.do(menu, 'wait 400', f'click role:menuitem label:"{item}"', 'wait 900'); a.shot(f'az-dialog-{n}'); a.do('key escape', 'wait 400')
    a.go('Performans'); a.do('click role:button label:"Performansın digər seçimləri"', 'wait 400'); a.shot('az-performance-menu')
    a.do('click role:menuitem label:"Şəbəkə təfərrüatlarına bax"', 'wait 700'); a.shot('az-network'); a.do('key escape', 'wait 300')
    check('nothing was ended', x.poll() is None); untranslated(a); return a

def language_cards():
    """Every device on Performance and the Select columns dialog, in Azerbaijani: mostly drawn text, for the photos."""
    a = App('language_cards', page='Performance', language='az'); a.do('wait 1500')
    for n, card in enumerate(('Yaddaş, ', 'Disk ', 'Wi-Fi, ', 'GPU, ')):
        if press(a, card): a.do('wait 1300'); a.shot(f'az-card-{n}')
    a.go('Təfərrüatlar'); a.do('wait 500', 'click role:columnheader label:PID right', 'wait 400', 'click role:menuitem label:"Sütunları seç…"', 'wait 1300'); a.shot('az-columns')
    a.do('key escape', 'wait 400'); a.go('Xidmətlər'); a.do('wait 1500'); a.shot('az-services'); untranslated(a); return a

def pages():
    """Photographs every page in both themes: target/check/shots/page-*.png"""
    names = ('Processes', 'Performance', 'App history', 'Startup apps', 'Users', 'Details', 'Services', 'Settings')
    jobs = [(p, t) for t in (1, 2) for p in names]
    for i in range(0, len(jobs), 4):
        apps = []
        for page, theme in jobs[i:i + 4]:
            before, cfg = set(windows()), f'{OUT}/cfg-page{i}-{len(apps)}'; os.makedirs(cfg + '/task-manager', exist_ok=True)
            json.dump({'appearance': theme, 'speed': 1, 'start_page': page, 'language': 'en'}, open(cfg + '/task-manager/settings.json', 'w'))
            env = dict(os.environ, XDG_CONFIG_HOME=cfg, PATH=f'{HERE}/bin:' + os.environ['PATH']); env.pop('WAYLAND_DISPLAY', None)
            # KWin's invisible desktop now and then doesn't show a new window for seconds, whatever the page.
            for again in range(3):
                app = subprocess.Popen([BIN], env=env, stderr=subprocess.DEVNULL); started.append(app)
                for _ in range(40):
                    if new := set(windows()) - before: break
                    time.sleep(.1)
                if new: break
                note('no window for', page, 'at try', again + 1); app.terminate(); app.wait()
            apps.append((app, new.pop(), f'page-{page.split()[0]}-{["", "light", "dark"][theme]}'))
        time.sleep(3.5)
        for app, w, name in apps: photo(f'{OUT}/shots/{name}.png', w); check('photo ' + name, True)
        for app, _, _ in apps: app.terminate(); app.wait()
        time.sleep(.5)

try:
    app = globals()[sys.argv[1]]()
    if app: app.close()
    print('done', flush=True)
finally:
    if sys.argv[1] == 'about':
        for p in started:
            for f in glob.glob(f'/var/tmp/*-{p.pid}-*.core'): os.remove(f)
    if sys.argv[1] == 'table': subprocess.run(['pkill', '-f', '^sleep 62001$'])  # the tree's child
    if sys.argv[1] == 'accept': subprocess.run(['pkill', '-fx', 'sleep 82001'])
    for p in started:
        if p.poll() is None: p.kill()
