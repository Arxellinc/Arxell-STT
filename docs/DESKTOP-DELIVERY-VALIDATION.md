# Desktop delivery: native tests and limits

This records source-level fixes and disposable-target tests, not universal app
support or installed release acceptance. All synthetic input below is confined
to private displays/buses and randomly named fixture fields. Real microphones,
user clipboard contents and user OpenCode profiles are not involved.

## Confirmed X11 failure and fix

The Xvfb/Openbox/Electron fixture originally received `Hllo ` instead of
`Héllo 世界`. XSync acknowledged processing on the X server, but the temporary
Unicode key mapping was restored before Electron consumed the input.

Current behavior:

- Use an unused, unpressed keycode, not an arbitrary highest keycode that could
  already be bound to a real key or shortcut.
- Keep its temporary mapping alive until the **bound field's text and caret**
  acknowledge the insertion. No arbitrary sleep substitutes for acknowledgement.
- Restore on normal completion, cancellation or acknowledgement error. If the
  mapping was changed by another client, report failure rather than overwrite
  the newer mapping. Cleanup cannot be guaranteed after process/driver crashes;
  this is a limitation of global X11 key remapping.
- Re-plan against fresh XKB state, including active layout group and CapsLock.
  Do not assume NumLock occupies Mod2. Held/latched shortcut modifiers refuse
  output; checks are retained during the batch.
- The pinned x11-dl binding declares `XkbStateRec.locked_group` in the wrong
  position relative to native `XKBstr.h`. A small local ABI-correct structure
  avoids reading CapsLock as a latched shortcut modifier. Offset/size tests and
  the real CapsLock fixture cover this boundary.
- Preflight batches of at most 64 characters. A known unsupported suffix does
  not cause its ASCII prefix to be typed first. Per-character focus, modifier
  and mapping checks still run; preflight is not a reservation against later
  keyboard/layout changes.

Terminal transports cannot read back PTY input as an editable field. On X11,
characters requiring temporary remapping are therefore refused **before that
batch sends any keys**. The transcript stays in Arxell. This is preferable to
silent missing letters, uncertain replay or clipboard changes without consent.

Wayland EIS likewise preflights the full bounded batch against the supplied XKB
layout. It still synchronizes and checks modifiers during character delivery.
Unsupported Unicode remains a retained-transcript error, not automatic paste.

## Running true-X11 fixtures

Build the Rust tests first:

```sh
./dev-build.sh test
python3 tests/isolated-x11.py
python3 tests/isolated-x11.py --caps-lock
python3 tests/isolated-x11.py --layout de --ack-loss
```

Dependencies: Xvfb, Openbox, xauth, xprop, setxkbmap, dbus-daemon, AT-SPI,
system Python's D-Bus bindings, and an Electron executable. Use `--electron`
to select one. The fixture creates a separate minimal Electron application;
it does not launch or modify the real OpenCode application/profile. Renderer
accessibility is explicitly enabled; unconfigured Electron support is not proven.

`--xvfb`, `--wm`, `--wm-library-dir`, `--wm-data-dir`, `--dbus-daemon` and
`--atspi-registry` support existing/unpacked test tooling without installing
packages system-wide. The runner never installs tools, guesses DISPLAY=:0,
disables X authentication, or connects to an inherited user display.

`--ack-loss` intentionally rejects the callback after sending a final Unicode
key. That key may be present or absent in the fixture; neither outcome permits
replay. The test checks restoration of the original **symbol mappings** and
rejects duplicated/unexpected output. Successful runs also verify incremental
Unicode insertion and refusal after focus moves to another field in the same app.

Failures retain only isolated fixture logs/snapshots in the printed temporary
directory. Do not copy Xauthority files or private control tokens into reports.

## XWayland is not a true-X11 test

To test Arxell's XWayland permission-dialog parenting while retaining a native
Wayland terminal and authorized EIS output:

```sh
./dev-build.sh build
python3 tests/wayland-terminal-e2e.py --case ipc-toggle --app-backend x11 --terminal ptyxis
```

The harness discovers the public X display declared by its own compositor,
verifies socket ownership against that compositor/its children, and uses only
the private runtime's Xauthority. It asserts that the actual `x11:` portal-parent
path ran, then compares shell-free PTY input with the in-app transcript.

This passed on the local isolated GNOME setup. Direct XTest on XWayland is a
different path (`isolated-x11.py --server xwayland`) and has failed acknowledgement
here. Do not route a Wayland session through XTest merely because Arxell's window
uses X11, and do not treat a missing acknowledgement as permission to replay.

## Acceptance still required

- Windows and macOS: installed native input, focus/modifier races, permissions,
  secure fields and application-specific behavior.
- Real non-US Wayland compositor layouts: German EIS planning has unit coverage,
  but the German native fixture above exercises **X11**, not EIS.
- Multiple active XKB groups, layout changes during delivery, permission/device
  revocation, sleep/wake, server/driver loss and sustained high-load behavior.
- Clipboard transports: ownership, multiple formats, asynchronous paste and
  restoration races. No universal/safe-timer clipboard fallback is enabled.
- Faster IPC batching: retain per-character safety checks until native race tests
  justify a change. Current 64-character batches are bounded, not assumed atomic.
