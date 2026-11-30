#!/usr/bin/python3
"""Run native XTest delivery in a private Xvfb/Openbox display and D-Bus.

Reuses the nonce-bound Electron fixture; never targets the user's X server or
OpenCode profile. Requires Xvfb, Openbox, xauth/xprop, setxkbmap, D-Bus, AT-SPI,
and an Electron executable. Optional --server xwayland compares XTest on a
private GNOME compositor; it is NOT a substitute for true-X11 acceptance.
No model inference or real microphone capture is used.
"""
import argparse
import importlib.util
import os
import secrets
import select
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('private_desktop', ROOT / 'tests/wayland-terminal-e2e.py')
private_desktop = importlib.util.module_from_spec(spec)
spec.loader.exec_module(private_desktop)


class X11Desktop(private_desktop.Desktop):
    """Actual Xorg/Xvfb, not XTest emulation mediated by a Wayland compositor."""
    def start(self):
        if self.args.wm_library_dir:
            self.env['LD_LIBRARY_PATH'] = str(self.args.wm_library_dir.resolve())
        if self.args.wm_data_dir:
            self.env['XDG_DATA_DIRS'] = str(self.args.wm_data_dir.resolve()) + ':/usr/local/share:/usr/share'
        auth = self.work / 'runtime/Xauthority'
        cookie = secrets.token_hex(16)
        # xauth writes only this private file; it does not connect to :0.
        subprocess.run(['xauth', '-f', str(auth)], input=f'add :0 . {cookie}\n', text=True, env=self.env,
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        read_fd, write_fd = os.pipe()
        try:
            with (self.work / 'xserver.log').open('wb') as log:
                server = subprocess.Popen([self.args.xvfb, '-displayfd', str(write_fd),
                    '-screen', '0', '1024x768x24', '-nolisten', 'tcp', '-auth', str(auth)],
                    env=self.env, stdout=log, stderr=subprocess.STDOUT, pass_fds=(write_fd,), start_new_session=True)
            self.processes.append(server)
            os.close(write_fd)
            write_fd = None
            assert select.select([read_fd], [], [], 8)[0], 'Private X server did not allocate a display'
            number = os.read(read_fd, 64).decode().strip()
            assert number.isdecimal(), 'Invalid private X display response'
        finally:
            os.close(read_fd)
            if write_fd is not None:
                os.close(write_fd)
        display = ':' + number
        subprocess.run(['xauth', '-f', str(auth)], input=f'add {display} . {cookie}\n', text=True, env=self.env,
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.env.pop('WAYLAND_DISPLAY', None)
        self.env.update(DISPLAY=display, XAUTHORITY=str(auth), GDK_BACKEND='x11', XDG_SESSION_TYPE='x11')
        self.spawn('bus', self.args.dbus_daemon, '--session', '--nofork', f'--address={self.bus_address}')
        private_desktop.until('private session bus', (self.work / 'runtime/bus').is_socket)
        self.bus = private_desktop.dbus.bus.BusConnection(self.bus_address)
        a11y = self.bus.get_object('org.a11y.Bus', '/org/a11y/bus', introspect=False)
        address = str(a11y.GetAddress(dbus_interface='org.a11y.Bus', timeout=6))
        assert address.startswith(f'unix:path={self.work}/runtime/'), 'Accessibility bus must be private'
        self.a11y = private_desktop.dbus.bus.BusConnection(address)
        if not self.a11y.name_has_owner(private_desktop.REGISTRY[0]):
            self.spawn('atspi', self.args.atspi_registry, AT_SPI_BUS_ADDRESS=address)
        config = self.work / 'openbox.xml'
        config.write_text('<openbox_config xmlns="http://openbox.org/3.4/rc"><focus><focusNew>yes</focusNew></focus></openbox_config>')
        wm = self.spawn('wm', self.args.wm, '--sm-disable', '--config-file', str(config))
        def wm_ready():
            assert wm.poll() is None, 'Private window manager stopped; see wm.log'
            result = subprocess.run(['xprop', '-root', '_NET_SUPPORTING_WM_CHECK'], env=self.env, capture_output=True, text=True, timeout=2)
            return result.returncode == 0 and 'window id #' in result.stdout
        private_desktop.until('private X11 window manager', wm_ready)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--dbus-daemon', default='dbus-daemon')
    parser.add_argument('--server', choices=('xvfb', 'xwayland'), default='xvfb')
    parser.add_argument('--xvfb', default='Xvfb')
    parser.add_argument('--wm', default='openbox')
    parser.add_argument('--wm-library-dir', type=Path)
    parser.add_argument('--wm-data-dir', type=Path)
    parser.add_argument('--layout', choices=('us', 'de'), default='us')
    parser.add_argument('--caps-lock', action='store_true')
    parser.add_argument('--ack-loss', action='store_true', help='Exercise remap restoration after an intentionally lost acknowledgement')
    parser.add_argument('--atspi-registry', default='/usr/libexec/at-spi2-registryd')
    parser.add_argument('--electron', type=Path, default=Path(os.environ.get('ARXELL_ELECTRON', '/opt/OpenCode/ai.opencode')))
    args = parser.parse_args()
    server_tools = ('gnome-shell', 'pipewire', 'wireplumber') if args.server == 'xwayland' else (args.xvfb, args.wm, 'xauth', 'xprop', 'setxkbmap')
    for tool in (args.dbus_daemon, args.atspi_registry, *server_tools):
        if not shutil.which(tool):
            parser.error(f'{tool} is required; no packages were installed')
    if not args.electron.is_file():
        parser.error('--electron must name an installed Electron executable')
    if args.server == 'xvfb':
        args.xvfb = str(Path(shutil.which(args.xvfb)).resolve())
        args.wm = str(Path(shutil.which(args.wm)).resolve())
    args.app_backend = 'x11'
    args.model = ROOT / 'models/unused-by-this-fixture'
    work = Path(tempfile.mkdtemp(prefix='arxell-x11-', dir='/tmp/opencode' if Path('/tmp/opencode').is_dir() else None))
    desktop = (private_desktop.Desktop if args.server == 'xwayland' else X11Desktop)(work, args)
    passed = False
    try:
        desktop.start()
        if args.server == 'xvfb':
            subprocess.run(['setxkbmap', '-layout', args.layout], env=desktop.env, check=True, timeout=5)
        elif args.layout != 'us':
            parser.error('XWayland layouts must be configured by its compositor, not setxkbmap')
        env = dict(desktop.env, GDK_BACKEND='x11', XDG_SESSION_TYPE='x11',
                   ARXELL_ELECTRON=str(args.electron.resolve()), ARXELL_DESKTOP_TEST_X11_XTEST='1',
                   ARXELL_FIXTURE_ARTIFACTS=str(work / 'fixture'))
        env.pop('WAYLAND_DISPLAY', None)
        if args.caps_lock:
            env['ARXELL_DESKTOP_TEST_CAPS_LOCK'] = '1'
        if args.ack_loss:
            env['ARXELL_DESKTOP_TEST_REMAP_ACK_LOSS'] = '1'
        # This is the private, verified display from Desktop.start, not an
        # inherited DISPLAY. Keep it for every native and Electron subprocess.
        subprocess.run([sys.executable, str(ROOT / 'tests/desktop-electron.py')],
                       env=env, cwd=ROOT, check=True, timeout=60)
        passed = True
    finally:
        desktop.close()
        if passed:
            shutil.rmtree(work)
        else:
            print(f'FAIL; private desktop logs retained in {work}', file=sys.stderr)


if __name__ == '__main__':
    main()
