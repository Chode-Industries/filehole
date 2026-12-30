#!/usr/bin/env python3
"""Runs Pump Wagon in a pseudo-terminal and ends it in every way there is. Each time the terminal has to come back as it was,
with nothing about the room left behind. Uses --demo, so nothing is opened and nobody is contacted.
  python3 check/terminal.py target/release/pump-wagon"""
import fcntl, os, pty, re, select, signal, struct, subprocess, sys, termios, time
EXE = os.path.abspath(sys.argv[1])
NAMES = ['Baron', 'Marigold', 'walrus', 'goat', 'pancake', 'Moose']

class Run:
    def __init__(self, *args, size=(140, 42), env=None):
        self.m, self.s = pty.openpty(); self.size(*size)
        self.before = termios.tcgetattr(self.s); self.out = b''
        e = {'PATH': '/usr/bin:/bin', 'HOME': '/tmp', 'TERM': 'xterm-256color', 'COLORTERM': 'truecolor', **(env or {})}
        self.p = subprocess.Popen([EXE, *args], stdin=self.s, stdout=self.s, stderr=self.s, env=e, start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
    def size(self, w, h): fcntl.ioctl(self.s, termios.TIOCSWINSZ, struct.pack('HHHH', h, w, 0, 0))
    def read(self, t=0.5):
        end, got = time.time() + t, b''
        while time.time() < end:
            if select.select([self.m], [], [], 0.05)[0]:
                try: got += os.read(self.m, 65536)
                except OSError: break
        self.out += got; return got
    def keys(self, *ks):
        for k in ks: os.write(self.m, k.encode() if isinstance(k, str) else k); self.read(0.15)
    def ended(self, t=4):
        end = time.time() + t
        while self.p.poll() is None and time.time() < end: self.read(0.05)
        self.read(0.1); return self.p.poll()

def check(name, ok, more=''):
    print(('ok    ' if ok else 'FAIL  ') + name + (f'  {more}' if more or not ok else '')); check.bad += not ok
check.bad = 0

def clean(r, name, code=0):
    c = r.ended()
    i = r.out.rfind(b'\x1b[?1049l'); after = r.out[i + 8:].decode('utf8', 'replace') if i >= 0 else ''
    last = r.out[:i][-90:]
    check(name, c == code and i >= 0 and b'\x1b[2J' in last and b'\x1b[?25h' in last and b'\x1b[?2004l' in last and termios.tcgetattr(r.s) == r.before and not any(n in after for n in NAMES) and r.out.count(b'\x1b[?1049h') == 1, f'exit {c}, after it: {after!r}')
    before = r.out[:r.out.find(b'\x1b[?1049h')]
    check(name + ': nothing before the other screen', not any(n.encode() in before for n in NAMES))
    titles = set(re.findall(rb'\x1b\]0;([^\x07]*)\x07', r.out)); check(name + ': title', titles <= {b'Pump Wagon', b'Untitled'}, str(titles))

r = Run('--demo'); r.read(1.0); check('draws', b'Holiday footage' in r.out); r.keys('Q', 'y'); r.read(0.4); r.keys('q'); clean(r, 'ends with Q y q')
r = Run('--demo'); r.read(0.6); r.keys('\x03', '\x03'); clean(r, 'ctrl+c twice')
r = Run(); r.read(0.4); r.keys('\x03'); clean(r, 'ctrl+c on the first screen')
r = Run(); r.read(0.4); r.keys('q'); clean(r, 'q on the first screen')
for s in ['SIGTERM', 'SIGHUP', 'SIGINT', 'SIGQUIT']: r = Run('--demo'); r.read(0.6); r.p.send_signal(getattr(signal, s)); clean(r, s)
r = Run('--demo', env={'PUMP_WAGON_PANIC': '1'}); r.read(0.8)
if r.p.poll() is not None: clean(r, 'a panic', 101)
else: r.p.kill(); r.p.wait(); print('skip  a panic (only in debug builds)')
# The window is gone: the other end of the terminal closes.
r = Run('--demo'); r.read(0.6); os.close(r.s); os.close(r.m); t = time.time()
while r.p.poll() is None and time.time() - t < 4: time.sleep(0.05)
check('the terminal itself is gone', r.p.poll() is not None, f'{time.time() - t:.1f} s')

r = Run('--demo'); r.read(0.8); r.size(90, 30); r.p.send_signal(signal.SIGWINCH); g = r.read(0.6); check('resize redraws all of it', b'Files' in g ); r.size(200, 60); g = r.read(0.6); check('resize without a signal', b'Files' in g); r.p.terminate(); clean(r, 'after resizing')
r = Run('--demo'); r.read(0.5); r.keys('c', '\x1b[200~hello\r\nqQyn\x1b[201~'); g = r.read(0.3); check('a paste is text, not keys', r.p.poll() is None and 'hello'.encode() in r.out); r.p.terminate(); clean(r, 'after a paste')
r = Run('--demo'); r.read(0.5); r.keys('i', 'l'); r.read(2.0); r.keys('\r'); check('copying the link', b'\x1b]52;c;aHR0cHM6Ly9' in r.out); r.p.terminate(); clean(r, 'after copying')
r = Run('--demo'); r.read(0.5); r.keys('x', 'y'); r.read(0.3); n = len(r.out); r.keys('\x1b'); r.keys('\x1b'); r.read(0.4); check('stealth: the title', b'\x1b]0;Untitled\x07' in r.out); r.p.terminate(); clean(r, 'after stealth')
r = Run('--demo', env={'NO_COLOR': '1'}); r.read(0.8); check('NO_COLOR sends none', not re.search(rb'\x1b\[[0-9;]*[34]8;[0-9;]*m', r.out) and b'Holiday' in r.out); r.p.terminate(); clean(r, 'after NO_COLOR')
r = Run('--demo', env={'COLORTERM': ''}); r.read(0.8); check('256 colours', b'38;5;' in r.out and b'38;2;' not in r.out); r.p.terminate(); clean(r, 'after 256 colours')
r = subprocess.run([EXE], stdin=subprocess.DEVNULL, capture_output=True); check('no terminal: says so', r.returncode == 1 and b'needs a terminal' in r.stderr)

def cost(name, args, keys=(), secs=6):
    r = Run(*args); r.read(1.5); r.keys(*keys); r.read(1.0)
    cpu = lambda: sum(map(int, open(f'/proc/{r.p.pid}/stat').read().rsplit(')', 1)[1].split()[11:13])) / os.sysconf('SC_CLK_TCK')
    a, n = cpu(), len(r.out); r.read(secs); b = cpu(); rss = next(l for l in open(f'/proc/{r.p.pid}/status') if 'VmRSS' in l).split()[1]
    print(f'cost  {name}: {(b - a) / secs * 100:.1f}% of a core, {(len(r.out) - n) / secs / 1000:.1f} KB/s sent, {int(rss) // 1024} MB'); r.p.terminate(); r.ended()
cost('first screen, idle', []); cost('Quiet, moving', ['--demo']); cost('Wagon, moving', ['--demo', '--look', 'wagon'])
cost('Wagon, first screen, idle', ['--look', 'wagon'])
print('all good' if not check.bad else f'{check.bad} failed'); sys.exit(check.bad > 0)
