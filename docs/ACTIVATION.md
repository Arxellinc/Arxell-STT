# Activation and background controls

## Shortcut modes

Settings → Shortcuts & delivery → **Shortcut mode**:

- **Press to start / stop**: existing toggle mode, with normal silence-stop.
- **Hold to speak · release to deliver**: hold the configured shortcut while
  speaking. Arxell shows recognition in-app, but types into the bound destination
  only after release/finalization. Thinking pauses and spoken controls do not
  stop a held session. A hard limit of 60 seconds (or a smaller configured session
  limit) prevents indefinite recording if the OS loses the release event.

Hold mode requires reliable press/release signals. On Wayland, a single function
key such as F8 avoids known modifier-order release problems in some portals.
Do not assume a timeout proves modifiers are physically released. If release is
lost, use Stop/Cancel from the tray, UI, or CLI. Permission and modifier checks
still apply to final delivery; unsupported fields keep the transcript in Arxell.

Escape cancels only while Arxell is focused. Explicit modified cancel shortcuts
can be global where supported. Already inserted text is never erased by Cancel.

## Desktop keybind / CLI controls

With Arxell already running and setup complete:

```sh
arxell-speak --toggle
arxell-speak --stop
arxell-speak --cancel
```

These commands do not focus Arxell. Bind `--toggle` in the compositor's normal
shortcut settings if its global-shortcut portal is unavailable. Plain
`arxell-speak` brings the existing main window forward.

Commands require the normal desktop session environment, not a headless shell.
If no instance is running, the app opens setup; it does **not** remember a request
to record later. If the model/microphone is not ready, activation is refused.
Forwarding reports command acceptance/errors, not eventual recognition success.
Never automatically retry an uncertain toggle result: the first request might
already have started or stopped recording.

The native owner lock is scoped to the OS-resolved application config directory.
Keep old preview versions closed: versions predating this lock cannot cooperate
with it. Do not delete `instance.lock` to work around a running owner; OS process
exit releases the lock automatically. `instance.endpoint.json` holds private local
control data, not a LAN credential. The IPC boundary is not intended to isolate
hostile programs already running as the same user.

## Background feedback

The tray menu provides **Open**, **Stop**, **Cancel**, and **Quit**. Status is
shown in the tray tooltip and window/task-switcher title, without transcript or
destination-field contents. Some Linux desktops do not display tray icons or
tooltips; CLI and in-app controls remain available. Closing the window still
quits Arxell—this update does not silently introduce background recording after
window closure.

Windows/macOS native activation and tray behavior still require acceptance tests.

## Character and delivery limits

Keyboard output is not unrestricted Unicode on every platform. EIS uses the
compositor's active layout. X11 may temporarily map an otherwise unavailable
character only when an editable destination can acknowledge it; terminal input
does not provide that acknowledgement. Unsupported batches keep the transcript
in Arxell rather than silently skipping characters or automatically pasting.
See [native delivery tests and limits](DESKTOP-DELIVERY-VALIDATION.md).
