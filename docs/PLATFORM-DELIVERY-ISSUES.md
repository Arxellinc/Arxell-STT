# Desktop Text Delivery & Platform Review (Linux, macOS, Windows)

> **Evidence caveat:** The original findings below are source-review hypotheses,
> not reproduced platform failures. Universal clipboard compatibility, blanket
> macOS failure predictions, and window-only delivery safety are not established.
> [IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) records corrections; retain
> exact-field and modifier safeguards until replacements are validated.

This document diagnoses **why streaming speech into external applications fails on Linux today**, identifies **concrete blockers that will fail on first real macOS testing**, notes remaining Windows pitfalls, and outlines the clean cross-platform architecture used by reliable dictation tools.

---

## 1. The Core Architectural Mistake: Full-Document Readback Accounting

Across Linux (`platform/linux.rs`), Windows (`platform/windows.rs`), and macOS (`platform/macos.rs`), Arxell enforces a strict invariant before and after every 64-character chunk:
1. Read the **entire text value** of the destination control (`GetText(0, -1)` / `DocumentRange.GetText` / `AXValue`) and exact caret offset.
2. Inject keystrokes one character at a time.
3. Poll the accessibility API for 300–500 ms until the entire document equals `before_prefix + inserted + before_suffix` and the caret equals `old_caret + inserted.len()`.
4. If anything differs by a single character or cursor offset, **permanently abort external typing for the rest of the session**.

While designed for safety, **this invariant is fundamentally incompatible with modern desktop applications**:
- **Virtualized code editors (VS Code, OpenCode, Cursor, Monaco, CodeMirror 6, JetBrains):** Accessibility nodes only expose the visible viewport or current line, auto-indent, insert smart quotes/brackets, or open autocomplete popups that alter `CaretOffset` or `GetNSelections`. Every such editor behavior looks like `"Destination text or cursor changed; delivery stopped"` and kills dictation.
- **Unconfigured Electron & Web apps:** Chromium/Electron disables renderer accessibility trees by default on Linux and macOS for performance unless an assistive technology explicitly activates them *before* or *via* platform-specific handshakes.
- **Non-empty text selection (`linux.rs:298`, `macos.rs:122`, `windows.rs:144`):** Selecting a word to replace it by dictating—standard OS behavior—immediately errors out with `"Clear the destination selection before dictating"`.

---

## 2. Why Linux Streaming Into Other Apps Fails Today (8 Concrete Root Causes)

### Issue L1: 512-Node BFS Cap Misses Focused Inputs in Real Apps (`platform/linux.rs:198, 333`)
`Destination::capture()` walks the **entire desktop session's AT-SPI tree** starting from `/org/a11y/atspi/accessible/root` using synchronous blocking D-Bus RPCs (`GetState`, `GetRoleName`, `GetChildren` per node) and stops hard at **512 visited nodes**:

```rust
// src-tauri/src/platform/linux.rs:198 & 333
if Instant::now() > deadline || seen.len() >= 512 { break; }
...
queue.extend(children.into_iter().take(512usize.saturating_sub(seen.len() + queue.len())));
```

In a real desktop with Chrome/Firefox, OpenCode, Slack, or VS Code open, an Electron window's DOM accessibility subtree routinely sits **1,000–10,000+ nodes** into a breadth-first walk—especially because line 333 truncates child enqueuing as soon as `seen + queue == 512`. The focused `<textarea>` or `contenteditable` node is simply never reached.

Meanwhile, `src-tauri/src/platform/linux_focus.rs:87-89` already subscribes to AT-SPI `focus` and `object:state-changed:focused` signals, **and discards every single event** instead of caching the exact `(bus_name, object_path)` of the currently focused widget! Querying the cached focused object directly (with a fallback walk scoped only to the `ACTIVE` top-level application window) eliminates the 512-node failure and cuts capture time from hundreds of D-Bus calls to ~3.

### Issue L2: Hardcoded 4-Role Whitelist Rejects Modern Editors (`platform/linux.rs:105`)
```rust
if !matches!(role.as_str(), "text" | "entry" | "paragraph" | "terminal") {
    return Err("Destination is not a supported text field.".into());
}
```
Real Linux apps expose editable inputs with roles such as `section` / `div` (`contenteditable` in Chromium/Electron, Slack, Notion, ProseMirror, TipTap), `document web`, `document frame`, `combo box`, `autocomplete`, `editbar`, and `spin button`. All of them are unconditionally refused even when `FOCUSED | SENSITIVE | EDITABLE_STATE` is set.

### Issue L3: Electron / Chromium Apps Started Before Arxell Expose No DOM Fields (`platform/linux.rs:147`)
`enable_accessibility()` flips `org.a11y.Status.IsEnabled = true` on the session bus, and `linux_focus.rs` registers event listeners. However, Electron and Chromium processes that were launched *before* `IsEnabled` became `true` (or running without `--force-renderer-accessibility` / `ACCESSIBILITY_ENABLED=1`) often expose only their top-level window frame (`role == "frame"`), never their internal HTML inputs. Notice `tests/desktop-electron.py:31` explicitly passes `--force-renderer-accessibility` to pass the fixture—real user apps like OpenCode or Slack do not have that flag passed at launch. When AT-SPI does not expose an inner editable text node, keyboard injection on Wayland/X11 should still be able to type into the focused non-elevated application window if the user opted in.

### Issue L4: UTF-8 Byte Length vs. Character Offset Bug in `EditableText::InsertText` (`platform/linux.rs:466`)
```rust
// src-tauri/src/platform/linux.rs:465-472
let inserted: bool = proxy(&self.connection, &self.object, EDITABLE)?
    .call("InsertText", &(self.caret, value, value.len() as i32)) ...
self.expected = expected;
self.caret += value.chars().count() as i32;
```
`self.caret` is a **character offset**, `value.len()` is **UTF-8 byte length**, and AT-SPI toolkit bridges (GTK3 `atk`, GTK4, Qt6) differ in whether `InsertText`'s `length` parameter counts UTF-8 bytes or Unicode characters (Qt's AT-SPI adapter slices by character count; GTK's varies by widget). For non-ASCII characters (`é`, `—`, smart quotes), either the toolkit inserts the wrong slice or `CaretOffset` advances differently than `value.chars().count()`, causing the post-insert `self.check()` loop (`lines 474-483`) to time out after 300 ms and permanently abort session typing.

### Issue L5: Per-Character Synchronous D-Bus + Double-EIS-Sync Stalls (`linux.rs:398-433`, `eis_keyboard.rs:398-400`)
For **every single character** in a 64-character batch:
1. `linux.rs:406-416` creates a fresh D-Bus proxy and executes 1–2 synchronous `GetState` / `GetRoleName` D-Bus calls to the target app.
2. `eis_keyboard.rs:398-400` executes:
   - `link.sync()` (full Wayland compositor round-trip)
   - `link.send()` (key press/release frames)
   - `link.sync()` (second full Wayland compositor round-trip)

Typing one 64-character phrase requires **64–128 synchronous AT-SPI D-Bus round-trips plus 128 Wayland EIS round-trips**, serialized through a `channel(1)` with a 400 ms `KEY_TIMEOUT`. If the target Electron renderer or GPU compositor hiccups briefly during live STT inference, `KEY_TIMEOUT` or the 300 ms acknowledgement deadline expires mid-word and permanently kills external typing for the session.

### Issue L6: Wayland EIS Keymap Planner Cannot Type `AltGr` Symbols or Non-Layout Characters (`eis_keyboard.rs:156-180`)
`plan_key()` only searches XKB Level 0 (unmodified) and Level 1 (`Shift_L`).
- On European/international layouts (German, French, Spanish, Nordic, etc.), essential characters like `@`, `{`, `}`, `[`, `]`, `\`, `~`, and `€` live on **Level 3 (`ISO_Level3_Shift` / `AltGr`)**.
- On US layouts, characters like `—` (em-dash), `é`, or curly quotes have no keycode at all.
- Whenever the speech model outputs *any* unmapped character, `plan_key()` returns `None` and **aborts external delivery for the entire session** (`eis_keyboard.rs:331`).

### Issue L7: `WAYLAND_DISPLAY` Assumption Breaks XWayland / WebKitGTK Fallbacks (`portal.rs:24`, `portal_parent.rs:45`)
`portal::wayland()` checks only `std::env::var_os("WAYLAND_DISPLAY").is_some()`. On Linux (especially NVIDIA systems or AppImage launches), WebKitGTK/GTK3 frequently runs under XWayland (`GDK_BACKEND=x11`) while `WAYLAND_DISPLAY` remains set in the environment. When the user clicks **Grant access**, `portal_parent.rs:45` sees `GdkX11Window != GdkWaylandWindow` and **returns a hard error** instead of passing an `x11:<xid>` parent window identifier (supported by the XDG portal spec) or empty parent string `""`.

### Issue L8: Missing Wayland `Deactivated` Signal Deadlocks Non-EIS Portals (`shortcuts.rs:464-493`)
As documented in `shortcuts.rs:249`, GNOME/Mutter drops the `GlobalShortcuts::Deactivated` signal if a user releases `Ctrl` before `Space`. `PressGate` has an `expire()` helper, **but `expire()` is never called during the 250 ms idle loop (`lines 464-467`)**—it only runs on the *next* `Activated` signal! Consequently, `app_state.shortcut_held` stays `true` for the entire dictation session. On compositors/portals without `ConnectToEIS` (e.g., KDE/older xdg-desktop-portal), `desktop.rs:278` sees `shortcut_held == true` forever, withholds all streaming text, and fails at the end of dictation with `"Desktop typing stopped: shortcut release not detected."`

---

## 3. macOS Pre-Test Audit (What Will Fail on First macOS Run)

`src-tauri/src/platform/macos.rs` compiles, but has not yet been tested on macOS hardware. Source inspection reveals **six high-probability failures** before testing even begins:

### Issue M1: Missing `AXManualAccessibility` Means Electron / Chrome / OpenCode Will Not Work
Just like Linux, Chromium and Electron apps on macOS (VS Code, OpenCode, Chrome, Arc, Brave, Slack, Discord, Obsidian) **do not build their Accessibility tree** until an assistive client sets the `AXManualAccessibility` boolean attribute to `kCFBooleanTrue` (and/or `AXEnhancedUserInterface`) on the target app's `AXUIElementCreateApplication(pid)`.
- Without this handshake, `system.attribute("AXFocusedUIElement")` (`macos.rs:158`) in OpenCode or VS Code returns either an error (`-25204` / `-25212`), the outer `AXWindow`, or an unpopulated `AXWebArea`, failing `Destination::capture()` 100% of the time.

### Issue M2: Restrictive `AXRole` & `AXSelectedText` Checks Reject Web/Rich Editors (`macos.rs:179, 205-210`)
- Line 179 restricts roles to `"AXTextField" | "AXTextArea" | "AXComboBox"`. ContentEditable web editors in Safari, WebKit, and Electron frequently report `AXWebArea` or `AXGroup`, and terminal emulators on macOS (`Terminal.app`, `iTerm2`, `Ghostty`, `Kitty`, `Alacritty`, `WezTerm`) almost never expose `AXTextArea` on their GPU/PTY view (`Terminal.app` exposes `AXTextArea` for scrollback, while `Ghostty`/`Kitty`/`Alacritty`/`WezTerm` expose `AXWindow` or `AXGroup`—meaning `macos.rs:179` rejects every GPU terminal *before* line 191 even checks the `terminal` process name!).
- Line 207 requires `AXUIElementIsAttributeSettable(element, "AXSelectedText") == true`, which many web/Electron fields leave `false` even when keyboard input works normally.

### Issue M3: `CGEventPostToPid` + `NULL` `CGEventSource` Routing Bugs (`macos.rs:285-294`)
1. `CGEventCreateKeyboardEvent(std::ptr::null(), 0, true)` passes a **`NULL` `CGEventSourceRef`**. On macOS, a `NULL` event source inherits hardware modifier flags from the HID system; if a user just released `Cmd+Shift+Space`, residual window-server modifier state can turn typed characters into `Cmd+<char>` app shortcuts! You should create a private source via `CGEventSourceCreate(kCGEventSourceStatePrivate)`.
2. `CGEventPostToPid(self.pid, ...)` bypasses the macOS WindowServer HID tap and Text Services Manager (TSM), which notoriously drops `CGEventKeyboardSetUnicodeString` events in Electron renderer processes, Java/JetBrains IDEs, and cross-process helper views. Standard macOS dictation tools verify frontmost PID (`NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier == pid`) and post to `kCGHIDEventTap` (or batch up to 20 UTF-16 code units per `CGEventKeyboardSetUnicodeString` call instead of 2 CGEvents per character).

### Issue M4: Missing `entitlements.plist` Will Break Packaged macOS Microphone & Signing (`Info.plist`, `tauri.conf.json`)
`src-tauri/Info.plist` sets `NSMicrophoneUsageDescription`, **but `src-tauri/tauri.conf.json` configures no `bundle.macOS.entitlements`**. Any signed / Hardened Runtime `.app` or `.dmg` built by Tauri on macOS requires `com.apple.security.device.audio-input` in its entitlements plist, or CoreAudio/CPAL will either fail to open the input stream or deliver all-zero silence frames.

### Issue M5: Unsigned Preview Builds Break macOS TCC (`AXIsProcessTrusted`) Across Updates
macOS ties Accessibility (`TCC.db`) and Microphone permissions to the app bundle's code-signing requirement (`CDHash` when unsigned). Every new unsigned preview build invalidates the previous grant—yet macOS System Settings still displays the toggle as **ON**, causing `AXIsProcessTrusted()` to return `false` forever until the user manually removes (`-`) and re-adds Arxell in System Settings or runs `tccutil reset Accessibility dev.arxell.speak`. Developer/internal builds need consistent ad-hoc/developer signing identity and clear UI guidance for stale TCC entries.

### Issue M6: Global `Escape` Registration Hijacks Foreground macOS & Windows Apps (`shortcuts.rs:209`)
While dictation is running, `register_cancel` binds bare `Escape` **globally across the entire OS** on macOS, Windows, and X11. Pressing `Escape` in Vim/Neovim, VS Code (to dismiss an IntelliSense popup), or a dialog while dictating is intercepted globally by Arxell. Default cancel should either be in-app only or require a modifier chord (e.g., `Alt+Escape` or pressing the dictation toggle shortcut).

---

## 4. Windows Delivery Fragility Note (`platform/windows.rs`)

The recent COM STA/MTA fix (`windows.rs:405`) and `WindowsFieldSnapshot` caret polling (`desktop.rs:128`) solved real bugs, **but the root cause of the reported Notepad / Firefox stops remains**:
- **Windows 11 Notepad** (WinUI 3 rich edit) and **Firefox / Chromium** asynchronously update `DocumentRange` and `GetSelection` on UI threads, and perform auto-capitalization, spellcheck composition, or newline normalization. Because `WindowsFieldSnapshot::acknowledges` (`desktop.rs:148`) demands byte-for-byte equality of the entire document (`DocumentRange.GetText(-1)`) after every 64-character chunk within 500 ms—and `insert_inner` (`windows.rs:325`) calls `GetFocusedElement()` + `CompareElements()` + `SendInput()` **once per character** instead of sending all UTF-16 code units in a single `SendInput(&inputs)` slice—any brief UI thread stall or editor formatting change aborts typing.

---

## 5. How Desktop Text Injection *Should* Be Architected

Every reliable cross-platform dictation app (Talon, Superwhisper, MacWhisper, Nerd Dictation, Handy) avoids full-document accessibility accounting and uses a **lightweight Focus Guard + Two-Tier Injection**:

### Principle 1: Verify *Window/Process Focus*, Not Full Document Contents
1. **On session start (or shortcut press):** Capture the foreground target's `(window_id, pid, is_password_or_secure)`—using `GetForegroundWindow` + optional lightweight UIA `IsPassword` check on Windows, `NSWorkspace` + `AXManualAccessibility` + `IsSecureEventInputEnabled` on macOS, and cached `linux_focus` event / X11 `_NET_ACTIVE_WINDOW` on Linux.
2. **Before injecting a text chunk:** Verify in **one fast call** that the same `(window_id, pid)` is still foreground and secure input is not active. **Never read `GetText(0, -1)` or enforce `CaretOffset` arithmetic.**
   - Users can replace selected text naturally.
   - Monaco, CodeMirror, OpenCode, terminals, unconfigured Electron apps, and browsers all work identically.
   - Moving focus to another window still immediately stops injection safely.

### Principle 2: Support Two Injection Transports (With Automatic / Per-Platform Selection)
1. **Batched Native Unicode / Keystroke Injection (For Live Streaming Deltas):**
   - **Windows:** Pack the entire sanitized delta chunk into a single `Vec<INPUT>` (`KEYEVENTF_UNICODE` down+up pairs) and call `SendInput` **once per chunk**, not once per character.
   - **macOS:** Create a `kCGEventSourceStatePrivate` source, chunk UTF-16 units in groups of up to 20 per `CGEventKeyboardSetUnicodeString`, and post via `kCGHIDEventTap` after verifying frontmost PID.
   - **Linux X11:** Batch `XTest` events (caching the keymap for the session instead of calling `XGetKeyboardMapping` on every character!).
   - **Linux Wayland:** Batch EIS key events with a single trailing `sync()` per chunk (not 2 per character), **add Level-3 (`AltGr`) lookup to `plan_key()`**, and fall back to Fast Paste whenever a character is outside the active XKB keymap (e.g., CJK, emoji, em-dash).
2. **Clipboard-Preserving Fast Paste (Default for Push-to-Talk / Utterance Finalization & Universal Fallback):**
   - Snapshot current clipboard contents (all MIME types or text/image) -> write dictated text to clipboard -> synthesize `Ctrl+V` (`Cmd+V` on macOS, `Ctrl+Shift+V` when `terminal == true` on Linux/Windows) -> restore original clipboard after 80–120 ms.
   - **Why offer this:** It works in **100% of applications**, handles arbitrary Unicode/accents/symbols regardless of keyboard layout, inserts 500 characters in <5 ms with a single undo (`Ctrl+Z`) step in the target editor, and bypasses broken Electron/Wayland accessibility trees completely.

### Principle 3: Add Push-to-Talk (Hold-to-Dictate) Alongside Toggle Mode
- In **Push-to-Talk** mode, the user holds a key (e.g., `RightAlt`, `F8`, `Ctrl+Space`), speaks, and releases the key to finalize and inject text.
- Because text is injected *after* the physical key is released, **shortcut modifier collisions disappear completely**, spoken stop cues are unnecessary, and the user always has tactile certainty of when the mic is live.
