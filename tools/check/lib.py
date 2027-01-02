"""Drives the debug build (feature `driver`) through a socket. See https://gpui-kit.com/docs/driver.md"""
import json, os, shutil, socket, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = ROOT + '/target/check'
BIN = ROOT + '/target/debug/task-manager'

def check(name, ok, extra=''):
    print('ok  ' if ok else 'FAIL', name, '' if ok else extra, flush=True)

def note(*what): print('note', *what, flush=True)

def windows():
    out = subprocess.run(['xprop', '-root', '_NET_CLIENT_LIST'], capture_output=True, text=True).stdout
    return [w for w in out.split('#')[-1].replace(',', ' ').split() if '0x' in w]

def photo(file, window=None):
    """An X error ends the program that takes the photo, as for a window that isn't on screen yet or was
    just closed but is still listed: try the others, and again."""
    r = None
    for _ in range(20):
        for w in [window] if window else windows():
            r = subprocess.run([sys.executable, HERE + '/xshot.py', w, file], capture_output=True, text=True)
            if r.returncode == 0: return
        time.sleep(.5)
    check('photo ' + file, False, f'{windows()} {r.stderr[-300:] if r else "no window"}')

def stat(pid): return open(f'/proc/{pid}/stat').read().rsplit(')', 1)[1].split()

class App:
    """One running window. `do` sends a driver command; a failed one is reported."""
    def __init__(self, name, page='Processes', size='1360x900', pkexec=None, wayland=False, keep=False, path='', bus=None, env={}, program=BIN, **settings):
        more = env
        self.name, self.cfg = name, f'{OUT}/cfg-{name}'
        # `keep` opens it again with what it saved; `size=None` leaves the size to the program.
        if not keep: shutil.rmtree(self.cfg, ignore_errors=True); os.makedirs(self.cfg + '/task-manager')
        if not keep: json.dump({'appearance': 1, 'speed': 1, 'start_page': page, 'language': 'en', **settings}, open(self.file, 'w'))
        sock = f'{OUT}/{name}.sock'
        if os.path.exists(sock): os.remove(sock)
        env = dict(os.environ, XDG_CONFIG_HOME=self.cfg, GPUI_KIT_DRIVER='socket:' + sock,
                   XDG_DATA_HOME=self.cfg + '/data')
        if size: env['GPUI_KIT_DRIVER_SIZE'] = size
        if not wayland: env.pop('WAYLAND_DISPLAY')
        # Never the real password dialog.
        env['PATH'] = f'{HERE}/pkexec-{pkexec or "refuse"}:{HERE}/bin:{path}:' + env['PATH']
        # Never the real session: `loginctl`, `busctl` and the like in `bin` only write down what they were told.
        env['XDG_CURRENT_DESKTOP'] = 'KDE'
        # Never a real browser or file manager: `bin/xdg-open` only writes down what it was asked for.
        self.asked = env['XDG_OPEN_LOG'] = f'{OUT}/opened-{name}'
        if os.path.exists(self.asked): os.remove(self.asked)
        env.update(more)
        if bus: env['DBUS_SESSION_BUS_ADDRESS'] = bus
        self.env = env; self.log = f'{OUT}/app-{name}.log'
        self.proc = subprocess.Popen([program], env=env, stdout=subprocess.DEVNULL, stderr=open(self.log, 'w'))
        for _ in range(100):
            if os.path.exists(sock): break
            time.sleep(.1)
        c = socket.socket(socket.AF_UNIX); c.connect(sock); self.io = c.makefile('rw')
        # The driver answers before the window is on screen, which can take the invisible desktop many seconds.
        for _ in range(0 if wayland else 200):
            if windows(): break
            time.sleep(.1)
        self.do('wait 1500')

    @property
    def file(self): return self.cfg + '/task-manager/settings.json'
    def settings(self): return json.load(open(self.file))

    def do(self, *lines, quiet=False):
        for line in lines:
            self.io.write(line + '\n'); self.io.flush(); r = json.loads(self.io.readline())
            if not r['ok'] and not quiet: check('command ' + line, False, r['error'][:400])
        return r

    def labels(self, query): return [e.get('label', '') for e in self.do('find ' + query, quiet=True).get('elements', [])]
    def opened(self): return open(self.asked).read().split('\n')[-2] if os.path.exists(self.asked) else None
    def orders(self):
        """Everything the fake programs were asked for since the last call."""
        lines = open(self.asked).read().split('\n')[:-1] if os.path.exists(self.asked) else []
        if lines: os.remove(self.asked)
        return lines
    def rows(self): return self.do('find role:row', quiet=True).get('elements', [])
    def go(self, page): self.do(f'click role:button label:"{page}"', 'wait 700')
    def search(self, text):
        self.do('key ctrl-f', 'key ctrl-a', f'type "{text}"' if text else 'key delete', 'wait 1500')
    def menu(self, cell, item):
        self.do(f'click role:cell label:{cell} right', 'wait 300', f'click label:"{item}"', 'wait 600')
    def choose(self, button, item): self.do(f'click label:"{button}"', 'wait 400', f'click label:"{item}"', 'wait 500')
    def shot(self, name):
        # The picture can lag behind a click; moving the pointer makes the window draw again.
        self.do('move 600 400', 'wait 1000', 'move 600 410', 'wait 1000'); photo(f'{OUT}/shots/{name}.png')
    def launch_again(self, **extra):
        """Starts the program a second time with the same settings; returns its exit code, or None if it stays."""
        env = {k: v for k, v in self.env.items() if not k.startswith('GPUI_KIT')}
        p = subprocess.Popen([BIN], env=dict(env, **extra), stderr=subprocess.DEVNULL)
        try: return p.wait(4)
        except subprocess.TimeoutExpired: p.kill(); p.wait()
    def children(self):
        """The root helpers. Programs that only look something up come and go."""
        return subprocess.run(['pgrep', '-P', str(self.proc.pid), '-f', '--', '--read-all-processes'], capture_output=True, text=True).stdout.split()
    def close(self):
        self.proc.terminate(); self.proc.wait()
        if text := open(self.log).read().strip(): note('log', text[-400:].replace('\n', ' | '))
