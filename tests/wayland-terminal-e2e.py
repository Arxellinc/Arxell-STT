#!/usr/bin/python3
"""Real GNOME Wayland shortcut → captured audio → WebView and VTE PTY input.

Run ./dev-build.sh build first. Requires dbus-daemon, GNOME Shell with the
GNOME portal/shortcut provider, at-spi2-registryd, PipeWire with its ALSA
plugin, WirePlumber, Python dbus, and GTK4/VTE 3.91 typelibs. No mock IPC.

The test creates its own headless compositor, private buses and virtual mic.
It approves permission dialogs only there. Its terminal has no shell; the
assertions read the bytes delivered to a raw PTY, not simulated UI events.
"""
import argparse
from collections import deque
import getpass
import json
import os
import re
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import wave

import dbus
import dbus.bus

ROOT = Path(__file__).resolve().parents[1]
ACCESSIBLE = 'org.a11y.atspi.Accessible'
ACTION = 'org.a11y.atspi.Action'
PROPERTIES = 'org.freedesktop.DBus.Properties'
REGISTRY = ('org.a11y.atspi.Registry', '/org/a11y/atspi/accessible/root')
MUTTER = 'org.gnome.Mutter.RemoteDesktop'
FOCUSED, SENSITIVE = 1 << 12, 1 << 24
CONTROL, SHIFT, SPACE, F8 = 0xffe3, 0xffe1, 0x20, 0xffc5
SHORTCUTS = {'function-key': '', 'chord': 'Ctrl+Space', 'modifier-first': 'Ctrl+Space',
             'held-modifier': 'Ctrl+Space', 'alternate-chord': 'Ctrl+Shift+K',
             'hold-to-speak': 'F8', 'ipc-toggle': ''}


def until(description, condition, timeout=12):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline:
        try:
            result = condition()
            if result:
                return result
        except (dbus.DBusException, FileNotFoundError) as error:
            last_error = error
        time.sleep(.08)
    raise AssertionError(f'Timed out: {description}') from last_error


class Desktop:
    def __init__(self, work, args):
        self.work, self.args = work, args
        self.processes = []
        for name in ('runtime', 'config', 'data', 'cache', 'state', 'home'):
            (work / name).mkdir(mode=0o700)
        self.bus_address = f'unix:path={work}/runtime/bus'
        # Deliberately do not inherit DISPLAY, session, audio or user data paths.
        self.env = dict(
            PATH=os.environ['PATH'], HOME=str(work / 'home'), LANG='C.UTF-8',
            USER=getpass.getuser(), XDG_RUNTIME_DIR=str(work / 'runtime'),
            XDG_CONFIG_HOME=str(work / 'config'), XDG_DATA_HOME=str(work / 'data'),
            XDG_CACHE_HOME=str(work / 'cache'), XDG_STATE_HOME=str(work / 'state'),
            DBUS_SESSION_BUS_ADDRESS=self.bus_address, DBUS_SYSTEM_BUS_ADDRESS=self.bus_address,
            XDG_SESSION_TYPE='wayland', XDG_CURRENT_DESKTOP='GNOME',
            WAYLAND_DISPLAY='wayland-arxell-test', GDK_BACKEND='wayland', GTK_A11Y='atspi',
            GSETTINGS_BACKEND='memory', GIO_USE_VFS='local', ARXELL_TRACE='1',
            ARXELL_MODEL=str(args.model),
        )

    def spawn(self, name, *command, **overrides):
        with (self.work / f'{name}.log').open('wb') as log:
            process = subprocess.Popen(command, cwd=self.work, env=dict(self.env, **overrides),
                                       stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                       start_new_session=True)
        self.processes.append(process)
        return process

    def close(self):
        for process in reversed(self.processes):
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
        for process in reversed(self.processes):
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()

    def trace(self):
        return (self.work / 'app.log').read_text(errors='replace')

    def start(self):
        self.spawn('bus', self.args.dbus_daemon, '--session', '--nofork', f'--address={self.bus_address}')
        until('private D-Bus socket', (self.work / 'runtime/bus').is_socket)
        self.bus = dbus.bus.BusConnection(self.bus_address)
        x11_options = ['--no-x11'] if self.args.app_backend == 'wayland' else []
        shell = self.spawn('shell', 'gnome-shell', '--wayland', '--headless', *x11_options,
                           '--virtual-monitor', '1024x768', '--wayland-display', self.env['WAYLAND_DISPLAY'])
        until('private Wayland socket', (self.work / 'runtime' / self.env['WAYLAND_DISPLAY']).is_socket)
        until('private Mutter remote-desktop service', lambda: self.bus.name_has_owner(MUTTER))
        assert self.pid(self.bus, MUTTER) == shell.pid, 'Refusing to send input to a compositor not started by this test'
        if self.args.app_backend == 'x11':
            # Mutter owns its XWayland listening sockets, including before an
            # on-demand X server starts. Only use socket inodes held by OUR
            # compositor. Never guess :0 or inherit the user's DISPLAY/auth.
            def private_xdisplay():
                sockets = set()
                processes = [shell.pid]
                seen = set()
                while processes:
                    pid = processes.pop()
                    if pid in seen:
                        continue
                    seen.add(pid)
                    try:
                        processes.extend(map(int, Path(f'/proc/{pid}/task/{pid}/children').read_text().split()))
                        for fd in Path(f'/proc/{pid}/fd').iterdir():
                            try:
                                link = os.readlink(fd)
                            except FileNotFoundError:
                                continue
                            if link.startswith('socket:['):
                                sockets.add(link[8:-1])
                    except FileNotFoundError:
                        continue
                displays = set()
                for row in Path('/proc/net/unix').read_text().splitlines()[1:]:
                    columns = row.split()
                    if len(columns) == 8 and columns[6] in sockets:
                        match = re.fullmatch(r'@?/tmp/\.X11-unix/X(\d+)', columns[7])
                        if match:
                            displays.add(match.group(1))
                # Newer Mutter exposes a second, restricted display for managed
                # services. Use its declared PUBLIC display, verified against
                # sockets held by this compositor or its XWayland child.
                public = re.search(r'Using public X11 display :(\d+)', (self.work / 'shell.log').read_text(errors='replace'))
                if not public or public.group(1) not in displays:
                    return None
                auth = list((self.work / 'runtime').glob('.mutter-Xwaylandauth.*'))
                if len(auth) != 1:
                    return None
                return ':' + public.group(1), str(auth[0])
            display, auth = until('XWayland socket/auth owned by private compositor', private_xdisplay)
            self.env.update(DISPLAY=display, XAUTHORITY=auth)
        a11y = self.bus.get_object('org.a11y.Bus', '/org/a11y/bus', introspect=False)
        address = str(a11y.GetAddress(dbus_interface='org.a11y.Bus', timeout=6))
        assert address.startswith(f'unix:path={self.work}/runtime/'), 'Accessibility bus is not private'
        self.a11y = dbus.bus.BusConnection(address)
        if not self.a11y.name_has_owner(REGISTRY[0]):
            self.spawn('atspi', self.args.atspi_registry, AT_SPI_BUS_ADDRESS=address)
            until('private accessibility registry', lambda: self.a11y.name_has_owner(REGISTRY[0]))
        # Test driver only: create a virtual keyboard on this private compositor
        # to exercise the real shortcut and consent UI. Arxell uses the normal
        # user-facing portals for both its shortcut and its output keyboard.
        mutter = self.bus.get_object(MUTTER, '/org/gnome/Mutter/RemoteDesktop', introspect=False)
        path = mutter.CreateSession(dbus_interface=MUTTER, timeout=3)
        self.keyboard = self.bus.get_object(MUTTER, path, introspect=False)
        self.keyboard.Start(dbus_interface=MUTTER + '.Session', timeout=3)
        self.tap(0xff1b)  # Leave the GNOME overview, if shown.

        wp = self.work / 'config/wireplumber/wireplumber.conf.d'
        wp.mkdir(parents=True)
        (wp / '90-fixture.conf').write_text('''wireplumber.profiles = { main = {
            monitor.alsa = disabled monitor.bluez = disabled
            monitor.v4l2 = disabled monitor.libcamera = disabled
        } }''')
        pw = self.work / 'config/pipewire/pipewire.conf.d'
        pw.mkdir(parents=True)
        (pw / '90-fixture.conf').write_text('''context.modules = [ {
            name = libpipewire-module-loopback args = { audio.position = [ MONO ]
                capture.props = { node.name = arxell_test_sink media.class = Audio/Sink }
                playback.props = { node.name = arxell_test_mic media.class = Audio/Source }
            }
        } ]''')
        self.spawn('pipewire', 'pipewire')
        until('private audio server', (self.work / 'runtime/pipewire-0').is_socket)
        self.spawn('wireplumber', 'wireplumber')
        alsa = self.work / 'alsa.conf'
        alsa.write_text('''pcm.!default { type pipewire capture_node "arxell_test_mic"
            hint { show on description "Arxell virtual microphone" } }''')
        self.env['ALSA_CONFIG_PATH'] = str(alsa)
        self.env['PIPEWIRE_NODE'] = 'arxell_test_mic'

    @staticmethod
    def pid(bus, service):
        return bus.call_blocking('org.freedesktop.DBus', '/org/freedesktop/DBus',
                                 'org.freedesktop.DBus', 'GetConnectionUnixProcessID',
                                 's', (service,), timeout=.5)

    def accessible_nodes(self, include):
        queue = deque([(REGISTRY, 0, None, '')])
        seen = set()
        while queue and len(seen) < 512:
            ref, depth, pid, process = queue.popleft()
            ref = tuple(ref)
            if not ref[0] or ref in seen:
                continue
            seen.add(ref)
            try:
                if depth == 1:
                    pid = self.pid(self.a11y, ref[0])
                    process = Path(f'/proc/{pid}/comm').read_text().strip()
                    if not include(pid, process):
                        continue
                node = self.a11y.get_object(*ref, introspect=False)
                if depth:
                    name = str(node.Get(ACCESSIBLE, 'Name', dbus_interface=PROPERTIES, timeout=.4))
                    role = str(node.GetRoleName(dbus_interface=ACCESSIBLE, timeout=.4))
                    state = node.GetState(dbus_interface=ACCESSIBLE, timeout=.4)
                    yield node, role, name, int(state[0]) if state else 0
                children = node.GetChildren(dbus_interface=ACCESSIBLE, timeout=.4)
                queue.extend((child, depth + 1, pid, process) for child in children)
            except (dbus.DBusException, FileNotFoundError):
                continue

    def named(self, label, include, *, role=None, state=0):
        return next((node for node, r, name, flags in self.accessible_nodes(include)
                     if name == label and r != 'label' and (role is None or role == r)
                     and (flags & state) == state), None)

    @staticmethod
    def click(node):
        return node.DoAction(dbus.Int32(0), dbus_interface=ACTION, timeout=3)

    def key(self, sym, down):
        self.keyboard.NotifyKeyboardKeysym(dbus.UInt32(sym), dbus.Boolean(down),
                                           dbus_interface=MUTTER + '.Session', timeout=3)

    def tap(self, sym):
        self.key(sym, True)
        time.sleep(.06)
        self.key(sym, False)
        time.sleep(.12)

    def shortcut(self, case):
        if case == 'ipc-toggle':
            self.command('--toggle')
            return
        if case == 'hold-to-speak':
            self.key(F8, True)
            time.sleep(.16)
            return  # Release explicitly after speech playback below.
        if case == 'function-key':
            self.tap(F8)
            return
        main_key = ord('K') if case == 'alternate-chord' else SPACE
        modifiers = (CONTROL, SHIFT) if case == 'alternate-chord' else (CONTROL,)
        for sym in modifiers:
            self.key(sym, True)
            time.sleep(.08)
        self.key(main_key, True)
        time.sleep(.16)
        if case == 'held-modifier':
            release = (main_key,)  # GNOME releases its shortcut; Ctrl remains held.
        elif case in ('modifier-first', 'alternate-chord'):
            release = (*modifiers, main_key)
        else:
            release = (main_key, *modifiers)
        for sym in release:
            self.key(sym, False)
            time.sleep(.08)

    def command(self, argument):
        result = subprocess.run([str(self.args.app), argument], env=dict(self.env, GDK_BACKEND=self.args.app_backend),
                                cwd=self.work, capture_output=True, text=True, timeout=10)
        assert result.returncode == 0, f'Local command {argument} failed: {result.stderr}'

    def run(self, case):
        config = self.work / 'config/dev.arxell.speak'
        config.mkdir()
        settings_file = config / 'settings.json'
        settings_file.write_text(json.dumps({
            'version': 4, 'model_path': str(self.args.model),
            'advanced': {'backend': self.args.backend, 'desktop_enabled': True, 'terminal_enabled': True},
            'shortcut': SHORTCUTS[case],
            'shortcut_mode': 'hold' if case == 'hold-to-speak' else 'toggle',
        }))
        app = self.spawn('app', str(self.args.app), GDK_BACKEND=self.args.app_backend)
        in_app = lambda pid, _process: pid == app.pid
        until('microphone check and model ready', lambda: 'setup microphone=verified' in self.trace()
              and 'model state=ready' in self.trace(), timeout=90)
        assert 'RemoteDesktop method=Start' not in self.trace(), 'Keyboard permission requested at startup'

        def click_setting(name):
            assert self.click(until(f'Arxell {name} button', lambda: self.named(name, in_app)))

        if case == 'function-key':
            click_setting('Settings')
            click_setting('Record shortcut')
            until('shortcut recorder owns keyboard focus', lambda: self.named('Stop recording', in_app, state=FOCUSED))
            self.tap(F8)
            click_setting('Stop recording')
            until('F8 recorded and saved by the WebView', lambda: json.loads(settings_file.read_text())['shortcut'] == 'F8')

        provider = lambda _pid, process: process == 'gnome-control-c'
        def approve_shortcut():
            if 'portal response method=BindShortcuts code=0' in self.trace():
                return True
            buttons = [n for n, r, name, _ in self.accessible_nodes(provider) if r == 'button' and name == 'Add']
            for node in reversed(buttons):
                try:
                    self.click(node)
                except dbus.DBusException:
                    continue
            return False
        if case != 'ipc-toggle':
            until('real GNOME global shortcut authorization', approve_shortcut)
        if case != 'function-key':
            click_setting('Settings')
        click_setting('Grant access')
        until('real RemoteDesktop permission request', lambda: 'RemoteDesktop method=Start' in self.trace())
        portal = lambda pid, _process: Path(f'/proc/{pid}/exe').resolve().name == 'xdg-desktop-portal-gnome'
        until('focused Remote Interaction switch in private GNOME', lambda:
              self.named('Allow Remote Interaction', portal, role='switch', state=FOCUSED))
        self.tap(SPACE)
        assert self.click(until('enabled Share button', lambda: self.named('Share', portal, role='button', state=SENSITIVE)))
        until('Arxell received keyboard permission', lambda: 'setup desktop_success=true' in self.trace())
        if self.args.app_backend == 'x11':
            assert 'portal parent backend=x11' in self.trace(), 'Did not exercise actual XWayland portal parenting'
        assert 'desktop keyboard transport=eis' in self.trace(), 'Test requires actual EIS modifier state, not the legacy fallback'
        click_setting('Settings')
        until('Arxell transcript visible', lambda: self.named('Editable transcript', in_app))

        sink = self.work / 'terminal-input'
        if self.args.terminal == 'ptyxis':
            # Do not let Ptyxis wrap the command in a systemd user scope:
            # there is deliberately no service manager on this private bus.
            bin_dir = self.work / 'terminal-bin'
            bin_dir.mkdir()
            fixture = self.spawn('terminal', str(Path(shutil.which('ptyxis')).resolve()), '--standalone',
                                 '--title', 'Arxell disposable terminal — no shell', '--', sys.executable,
                                 str(ROOT / 'tests/fixtures/terminal-input-sink.py'), str(sink), PATH=str(bin_dir))
        else:
            fixture = self.spawn('terminal', sys.executable, str(ROOT / 'tests/fixtures/wayland-terminal.py'), str(sink),
                                 GI_TYPELIB_PATH=self.args.vte_typelib_dir)
        until('shell-free PTY', sink.exists)
        until('terminal has focus on the test display', lambda: any(
            role == 'terminal' and flags & FOCUSED
            for _, role, _, flags in self.accessible_nodes(lambda pid, _: pid == fixture.pid)))
        assert sink.read_bytes() == b'', 'Fixture started with unexpected input'
        self.shortcut(case)
        until('global shortcut started recording', lambda: 'session id=1 state=listening' in self.trace())
        until('Arxell bound the external terminal', lambda: 'desktop target keyboard_input=true terminal=true' in self.trace())

        audio = self.work / 'speech.wav'
        with wave.open(str(ROOT / 'tests/fixtures/jfk.wav'), 'rb') as src, wave.open(str(audio), 'wb') as out:
            out.setparams(src.getparams())
            out.writeframes(bytes(src.getframerate() * src.getsampwidth() * src.getnchannels() // 2)
                            + src.readframes(src.getnframes()))
        playback = self.spawn('playback', 'pw-play', '--target', 'arxell_test_sink', str(audio))
        if case not in ('held-modifier', 'hold-to-speak'):
            until('PTY received live characters before dictation finished', sink.read_bytes, timeout=30)
            assert 'session id=1 state=finalizing' not in self.trace(), 'Text reached the PTY only after dictation ended'
        assert playback.wait(timeout=25) == 0, 'Fixture playback failed'
        if case == 'ipc-toggle':
            self.command('--stop')
        if case == 'hold-to-speak':
            assert sink.read_bytes() == b'', 'Hold mode delivered before release'
            assert 'session id=1 state=complete' not in self.trace(), 'Thinking pauses ended a held session'
            self.key(F8, False)
        until('dictation finished', lambda: 'session id=1 state=complete' in self.trace(), timeout=40)

        def transcript():
            node = self.named('Editable transcript', in_app)
            if node:
                text = str(node.GetText(dbus.Int32(0), dbus.Int32(-1), dbus_interface='org.a11y.atspi.Text', timeout=2))
                if 'what you can do for your country' in text.casefold():
                    return text
            return None
        text = until('real WebView contains the recognized speech', transcript)
        deactivated = 'portal shortcut event=Deactivated' in self.trace()
        if case == 'held-modifier':
            assert deactivated, 'Test must distinguish a released shortcut from a modifier still held'
            assert 'reason=modifiers_not_clear' in self.trace(), 'No explicit held-modifier stop'
            assert sink.read_bytes() == b'', 'Arxell must not type while Ctrl is held'
            self.key(CONTROL, False)
            print(f'PASS {case}: WebView kept {len(text)} characters; terminal got nothing while Ctrl was down', flush=True)
            return
        # Compare raw bytes, not visible terminal output: even an extra Enter,
        # control character, or duplicated prefix fails the test.
        until('entire transcript reached the PTY', lambda: len(sink.read_bytes()) >= len(text.encode()))
        assert sink.read_bytes() == text.encode(), 'Raw terminal bytes differ from the Arxell transcript'
        if case == 'ipc-toggle':
            self.command('--cancel')
            assert 'session id=2' not in self.trace(), 'Stop/cancel unexpectedly started another recording'
        print(f'PASS {case}: live PTY and WebView match ({len(text.encode())} bytes); portal release reported: {deactivated}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--case', choices=('all', *SHORTCUTS), default='all')
    parser.add_argument('--app-backend', choices=('wayland', 'x11'), default='wayland',
                        help='Run Arxell natively or under private XWayland; terminal remains native Wayland')
    parser.add_argument('--app', type=lambda p: Path(p).resolve(), default=ROOT / '.local/target/debug/arxell-speak')
    parser.add_argument('--model', type=lambda p: Path(p).resolve(), default=ROOT / 'models/parakeet-unified-en-0.6b-Q4_K_M.gguf')
    parser.add_argument('--backend', choices=('Auto', 'CpuOnly', 'GpuOnly'), default='Auto')
    parser.add_argument('--dbus-daemon', default='dbus-daemon')
    parser.add_argument('--atspi-registry', default='/usr/libexec/at-spi2-registryd')
    parser.add_argument('--terminal', choices=('vte', 'ptyxis'), default='vte')
    parser.add_argument('--vte-typelib-dir', default=os.environ.get('GI_TYPELIB_PATH', ''))
    args = parser.parse_args()
    for tool in (args.dbus_daemon, args.atspi_registry, 'gnome-shell', 'pipewire', 'wireplumber', 'pw-play', str(args.app)):
        if not shutil.which(tool):
            parser.error(f'{tool} is required for the native test')
    if args.terminal == 'ptyxis' and not shutil.which('ptyxis'):
        parser.error('--terminal ptyxis requires Ptyxis')
    if not args.model.is_file():
        parser.error('A verified Parakeet model file is required; no models are downloaded by this test')
    for case in SHORTCUTS if args.case == 'all' else (args.case,):
        work = Path(tempfile.mkdtemp(prefix='arxell-wayland-', dir='/tmp/opencode' if Path('/tmp/opencode').is_dir() else None))
        desktop = Desktop(work, args)
        try:
            desktop.start()
            desktop.run(case)
        except BaseException:
            print(f'FAIL {case}; isolated test logs: {work}', file=sys.stderr, flush=True)
            raise
        finally:
            desktop.close()
        shutil.rmtree(work)


if __name__ == '__main__':
    main()
