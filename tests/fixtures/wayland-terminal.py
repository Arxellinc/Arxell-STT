#!/usr/bin/python3
"""GTK4/VTE regression target: capture real PTY input without a shell."""
import os
from pathlib import Path
import sys
import tty

import gi

gi.require_version('Gtk', '4.0')
gi.require_version('Vte', '3.91')
from gi.repository import GLib, Gtk, Vte

output = Path(sys.argv[1])
master, slave = os.openpty()
tty.setraw(slave)
os.set_blocking(slave, False)
terminal = Vte.Terminal()
terminal.set_pty(Vte.Pty.new_foreign_sync(master, None))  # VTE owns master now.
window = Gtk.Window(title='Arxell disposable terminal — no shell')
window.set_default_size(680, 280)
window.set_child(terminal)
loop = GLib.MainLoop()
window.connect('close-request', lambda _: loop.quit() or False)

with output.open('xb', buffering=0) as received:
    def read_pty(_fd, _condition):
        try:
            received.write(os.read(slave, 4096))
        except BlockingIOError:
            pass
        return GLib.SOURCE_CONTINUE

    GLib.io_add_watch(slave, GLib.PRIORITY_DEFAULT, GLib.IO_IN, read_pty)
    window.present()
    terminal.grab_focus()
    os.write(slave, b'Isolated VTE test terminal. No shell is attached.\r\n')
    loop.run()
