#!/usr/bin/env python3
"""Run mock-IPC WebKit suites on an isolated Broadway display and storage.
Requires the system Python's GTK3/WebKit2 4.1 bindings and broadwayd. No OS
permissions are requested and no synthetic input reaches the user's desktop.
"""
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parent.parent
SUITES = ('ui-history.py', 'ui-shortcuts.py', 'ui-setup.py', 'ui-recovery-model.py')
selected = sys.argv[1:] or SUITES
if any(name not in SUITES for name in selected):
    sys.exit('Choose suites from: ' + ', '.join(SUITES))
if not shutil.which('broadwayd'):
    sys.exit('broadwayd is required; no system packages were installed.')
BOOTSTRAP = """
import gi,runpy,sys
gi.require_version('Gtk','3.0');gi.require_version('Gdk','3.0')
from gi.repository import Gdk,Gtk
# Unconnected Broadway screens may report -1 DPI, giving WebKit negative CSS
# geometry. Explicitly set test-display DPI, not a user/system preference.
Gdk.Screen.get_default().set_resolution(96)
Gtk.Settings.get_default().set_property('gtk-xft-dpi',96*1024)
runpy.run_path(sys.argv[1],run_name='__main__')
"""
failed = False
with tempfile.TemporaryDirectory(prefix='arxell-ui-tests-') as directory:
    root = Path(directory)
    runtime = root/'runtime'
    runtime.mkdir(mode=0o700)
    env = os.environ.copy()
    env.update(GDK_BACKEND='broadway', BROADWAY_DISPLAY=':1', XDG_RUNTIME_DIR=str(runtime), WEBKIT_DISABLE_COMPOSITING_MODE='1')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    daemon = subprocess.Popen(['broadwayd', '-a', '127.0.0.1', '-p', str(port), ':1'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    try:
        time.sleep(.3)
        if daemon.poll() is not None:
            sys.exit('Isolated display failed: ' + daemon.stderr.read())
        for suite in selected:
            testenv = env.copy()
            for key, subdir in [('XDG_DATA_HOME', 'data'), ('XDG_CONFIG_HOME', 'config'), ('XDG_CACHE_HOME', 'cache')]:
                path = root/suite/subdir
                path.mkdir(parents=True, mode=0o700)
                testenv[key] = str(path)
            print(f'--- {suite}: isolated display/storage; mock native IPC ---', flush=True)
            process = subprocess.Popen(['/usr/bin/python3', '-c', BOOTSTRAP, str(ROOT/'tests'/suite)], cwd=ROOT, env=testenv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
            try:
                output, _ = process.communicate(timeout=100)
                print(output, flush=True)
                failed |= process.returncode != 0
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.communicate(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.communicate()
                print('TIMEOUT', flush=True)
                failed = True
    finally:
        daemon.terminate()
        try:
            daemon.wait(timeout=5)
        except subprocess.TimeoutExpired:
            daemon.kill()
            daemon.wait()
sys.exit(1 if failed else 0)
