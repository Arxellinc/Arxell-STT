#!/usr/bin/python3
"""A shell-free command for testing input to a real terminal emulator."""
import os
from pathlib import Path
import sys
import tty

tty.setraw(sys.stdin.fileno())
with Path(sys.argv[1]).open('xb', buffering=0) as received:
    os.write(sys.stdout.fileno(), b'Isolated terminal input capture. No shell is attached.\r\n')
    while data := os.read(sys.stdin.fileno(), 4096):
        received.write(data)
