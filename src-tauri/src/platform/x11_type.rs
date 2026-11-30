//! Explicitly consented X11 keyboard delivery via the server XTest extension.
//!
//! X11 has no operating-system permission mechanism: any client may inject
//! input. Arxell therefore refuses to synthesize keys until the user enables
//! "X11 keyboard delivery" in Settings; that opt-in is the only consent X11
//! can express. Before each chunk, the focused X window is verified to belong
//! to the captured destination process, so typed events cannot silently land
//! in another application. This replaces the former AT-SPI
//! DeviceEventController path, which required no consent of any kind and
//! demonstrably delivered nothing in native testing.
use std::sync::Mutex;
use std::sync::{
    LockResult, MutexGuard, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use x11_dl::xlib::{self, Xlib};
use x11_dl::xtest::Xf86vmode as Xtest;

static CONSENT: AtomicBool = AtomicBool::new(false);
static AVAILABLE: OnceLock<bool> = OnceLock::new();

const XK_SHIFT_L: xlib::XID = 0xffe1;
const XA_CARDINAL: xlib::Atom = 6;
const ANY_PROPERTY_TYPE: xlib::Atom = 0;
const POINTER_ROOT: xlib::Window = 1;

pub fn set_consent(enabled: bool) {
    CONSENT.store(enabled, Ordering::Release);
}
pub fn consented() -> bool {
    CONSENT.load(Ordering::Acquire)
}

/// The gate every X11 capture must pass before any key is synthesized.
pub fn keyboard_allowed() -> Result<(), String> {
    check_keyboard_access(consented(), available)
}

// Keep policy tests independent of the process-wide consent flag and display.
fn check_keyboard_access(
    consent: bool,
    xtest_available: impl FnOnce() -> bool,
) -> Result<(), String> {
    if !consent {
        return Err(
            "X11 sessions have no system keyboard permission. Enable 'X11 keyboard delivery' in Settings → Shortcuts & delivery before typing into other applications."
                .into(),
        );
    }
    if !xtest_available() {
        return Err(
            "This display does not provide the XTest keyboard extension; external typing is unavailable here."
                .into(),
        );
    }
    Ok(())
}

/// One process-wide probe; a failed open is remembered, not retried per key.
pub fn available() -> bool {
    *AVAILABLE.get_or_init(|| with_session(|_| Ok(())).is_ok())
}

fn open() -> Result<Session, String> {
    let xlib = Xlib::open().map_err(|e| e.to_string())?;
    let xtest = Xtest::open().map_err(|e| e.to_string())?;
    // SAFETY: XOpenDisplay returns an owned connection for this thread; it is
    // stored and closed exactly once by the owning Session's Drop.
    let display = unsafe { (xlib.XOpenDisplay)(std::ptr::null()) };
    if display.is_null() {
        return Err("No X display is available.".into());
    }
    let mut base = 0;
    let mut err_base = 0;
    let mut ev1 = 0;
    let mut ev2 = 0;
    // SAFETY: all outputs point at initialized local variables.
    let ok = unsafe {
        (xtest.XTestQueryExtension)(display, &mut ev1, &mut ev2, &mut base, &mut err_base)
    };
    if ok == 0 {
        // SAFETY: closing the display we opened above on this same thread.
        unsafe { (xlib.XCloseDisplay)(display) };
        return Err("The XTest extension is not available on this display.".into());
    }
    Ok(Session {
        display,
        xlib,
        xtest,
    })
}

struct Session {
    display: *mut xlib::Display,
    xlib: Xlib,
    xtest: Xtest,
}
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the connection was opened by `open` on this thread and is
        // closed exactly once here.
        unsafe { (self.xlib.XCloseDisplay)(self.display) };
    }
}
unsafe impl Send for Session {}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn with_session<T>(work: impl FnOnce(&Session) -> Result<T, String>) -> Result<T, String> {
    fn borrow() -> LockResult<MutexGuard<'static, Option<Session>>> {
        SESSION.lock()
    }
    let mut guard = borrow().map_err(|_| "Keyboard connection state failed")?;
    if guard.is_none() {
        *guard = Some(open()?);
    }
    work(guard.as_ref().expect("session was just opened"))
}

/// Unicode keysym encoding: Latin-1 keeps its code point; everything above
/// uses the 0x0100_0000 | codepoint plane reserved for Unicode.
pub fn keysym_for(c: char) -> xlib::XID {
    let code = c as u32;
    if code <= 0xff {
        code as xlib::XID
    } else {
        0x0100_0000 | code as xlib::XID
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// The keysym already exists on the keyboard: press this keycode.
    Key { keycode: u8, shift: bool },
    /// Not on the keyboard: temporarily bind it to a spare keycode.
    Remap { keysym: xlib::XID },
}

/// Pure lookup over `(keycode, level-0 keysym, level-1/shift keysym)` rows.
/// Only base and shifted levels are used; higher levels are not synthesized.
pub fn plan_typing(keysym: xlib::XID, keymap: &[(u8, xlib::XID, xlib::XID)]) -> Plan {
    for &(keycode, base, shifted) in keymap {
        if base == keysym {
            return Plan::Key {
                keycode,
                shift: false,
            };
        }
        if shifted == keysym {
            return Plan::Key {
                keycode,
                shift: true,
            };
        }
    }
    Plan::Remap { keysym }
}

struct KeyboardMap<'a> {
    session: &'a Session,
    raw: xlib::XkbDescPtr,
}

// x11-dl 2.21 declares locked_group after latched_group, unlike XKBstr.h.
// That shifts every modifier field. Match the native ABI explicitly instead
// of interpreting CapsLock as a latched shortcut modifier.
#[repr(C)]
#[derive(Default)]
struct KeyboardState {
    group: u8,
    locked_group: u8,
    base_group: u16,
    latched_group: u16,
    mods: u8,
    base_mods: u8,
    latched_mods: u8,
    locked_mods: u8,
    compat_state: u8,
    grab_mods: u8,
    compat_grab_mods: u8,
    lookup_mods: u8,
    compat_lookup_mods: u8,
    ptr_buttons: u16,
}

fn keyboard_state(session: &Session) -> Result<KeyboardState, String> {
    let mut state = KeyboardState::default();
    // SAFETY: the C function takes the XKBstr.h layout above; the cast corrects
    // the Rust binding's inaccurate declaration, not the native allocation.
    if unsafe {
        (session.xlib.XkbGetState)(
            session.display,
            0x100,
            (&mut state as *mut KeyboardState).cast(),
        )
    } != 0
    {
        return Err("X11 keyboard state unavailable; nothing typed.".into());
    }
    Ok(state)
}
impl Drop for KeyboardMap<'_> {
    fn drop(&mut self) {
        // SAFETY: XkbGetMap returned this owned keyboard description.
        unsafe {
            (self.session.xlib.XkbFreeKeyboard)(self.raw, 0, 1);
        }
    }
}
impl KeyboardMap<'_> {
    fn symbol(&self, code: u8, state: u32) -> xlib::XID {
        let mut consumed = 0;
        let mut symbol = 0;
        // SAFETY: the keyboard description is owned and valid; outputs local.
        unsafe {
            (self.session.xlib.XkbTranslateKeyCode)(
                self.raw,
                code,
                state,
                &mut consumed,
                &mut symbol,
            );
        }
        symbol
    }
    fn harmless_locks(&self) -> Result<u8, String> {
        // Discover actual modifier bindings rather than assuming NumLock=Mod2.
        let modifiers = unsafe { (self.session.xlib.XGetModifierMapping)(self.session.display) };
        if modifiers.is_null() {
            return Err("X11 modifier map unavailable.".into());
        }
        let mut mask = 0;
        let valid = unsafe {
            let count = (*modifiers).max_keypermod;
            if (0..=256).contains(&count) && (count == 0 || !(*modifiers).modifiermap.is_null()) {
                for modifier in 0..8 {
                    for offset in 0..count {
                        let code = *(*modifiers)
                            .modifiermap
                            .add((modifier * count + offset) as usize);
                        if code != 0 && matches!(self.symbol(code, 0), 0xff7f | 0xffe5 | 0xffe6) {
                            mask |= 1 << modifier; // NumLock, CapsLock, ShiftLock
                        }
                    }
                }
                true
            } else {
                false
            }
        };
        // SAFETY: free the modifier map on every path, including invalid size.
        unsafe {
            (self.session.xlib.XFreeModifiermap)(modifiers);
        }
        if valid {
            Ok(mask)
        } else {
            Err("X11 modifier map invalid.".into())
        }
    }
}

fn read_keymap(session: &Session) -> Result<Vec<(u8, xlib::XID, xlib::XID)>, String> {
    const CORE_KEYBOARD: u32 = 0x100;
    let state = keyboard_state(session)?;
    // Fetch fresh client map data (types/symbols/modifiers) instead of using
    // Xlib's potentially stale cache after a temporary mapping or layout change.
    let raw = unsafe { (session.xlib.XkbGetMap)(session.display, 0x07, CORE_KEYBOARD) };
    if raw.is_null() {
        return Err("X11 XKB keyboard map unavailable.".into());
    }
    let map = KeyboardMap { session, raw };
    let harmless_locks = map.harmless_locks()?;
    if state.base_mods != 0 || state.latched_mods != 0 || state.locked_mods & !harmless_locks != 0 {
        crate::app::trace(format_args!(
            "x11 modifiers blocked base={} latched={} locked={} harmless={}",
            state.base_mods, state.latched_mods, state.locked_mods, harmless_locks
        ));
        return Err("Keyboard modifiers are held or latched; X11 typing stopped.".into());
    }
    let (min, max) = unsafe { ((*raw).min_key_code, (*raw).max_key_code) };
    if min < 8 || max < min {
        return Err("X11 keycode range invalid.".into());
    }
    // XkbBuildCoreState combines effective modifiers and the active group.
    // Translation accounts for Caps/NumLock and non-primary layout groups.
    // Use effective event modifiers. XKB lookup_mods may deliberately omit
    // locks under server controls; synthetic events still obey CapsLock.
    let mask = u32::from(state.mods) | (u32::from(state.group) << 13);
    Ok((min..=max)
        .map(|code| {
            (
                code,
                map.symbol(code, mask),
                map.symbol(code, mask | xlib::ShiftMask),
            )
        })
        .collect())
}

fn sync(session: &Session) {
    // SAFETY: flushing the owned connection; no arguments to validate.
    unsafe { (session.xlib.XSync)(session.display, 0) };
}

fn press(session: &Session, keycode: u8, pressed: bool) -> Result<(), String> {
    // SAFETY: XTestFakeKeyEvent takes the owned display, a keycode within the
    // server range, a boolean press state and a zero (no) delay.
    let ok = unsafe {
        (session.xtest.XTestFakeKeyEvent)(
            session.display,
            keycode as std::ffi::c_uint,
            i32::from(pressed),
            0,
        )
    };
    sync(session);
    if ok == 0 {
        return Err("The X server refused a synthetic key event; typing stopped.".into());
    }
    Ok(())
}

fn window_pid(session: &Session, window: xlib::Window) -> Option<i64> {
    // SAFETY: XInternAtom with only_if_exists=true returns 0 for absent atoms;
    // the name is a static NUL-terminated literal.
    let atom = unsafe { (session.xlib.XInternAtom)(session.display, c"_NET_WM_PID".as_ptr(), 1) };
    if atom == 0 {
        return None;
    }
    let mut kind = 0;
    let mut format = 0;
    let mut items: std::ffi::c_ulong = 0;
    let mut remaining: std::ffi::c_ulong = 0;
    let mut data: *mut u8 = std::ptr::null_mut();
    // SAFETY: all outputs point at initialized locals; XGetWindowProperty
    // allocates data that we free below on the same connection.
    let ok = unsafe {
        (session.xlib.XGetWindowProperty)(
            session.display,
            window,
            atom,
            0,
            1,
            0,
            ANY_PROPERTY_TYPE,
            &mut kind,
            &mut format,
            &mut items,
            &mut remaining,
            &mut data,
        )
    };
    if ok != 0 || data.is_null() {
        return None;
    }
    let mut pid = None;
    // SAFETY: the server wrote a 32-bit cardinal at data when kind/format
    // match; reading that one word is within the allocation it returned.
    if kind == XA_CARDINAL && format == 32 && items >= 1 && !data.is_null() {
        pid = Some(unsafe { *(data.cast::<i64>()) });
    }
    // SAFETY: freeing the property data returned above.
    unsafe { (session.xlib.XFree)(data.cast()) };
    pid
}

fn parent_of(session: &Session, window: xlib::Window) -> Option<xlib::Window> {
    let mut root = 0;
    let mut parent = 0;
    let mut children: *mut xlib::Window = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: outputs are initialized locals; the children array is freed
    // immediately on the same connection.
    let ok = unsafe {
        (session.xlib.XQueryTree)(
            session.display,
            window,
            &mut root,
            &mut parent,
            &mut children,
            &mut count,
        )
    };
    if ok == 0 {
        return None;
    }
    if !children.is_null() {
        // SAFETY: freeing the array returned above.
        unsafe { (session.xlib.XFree)(children.cast()) };
    }
    (parent != 0 && parent != root).then_some(parent)
}

/// Fail closed unless the X server's current focus belongs to the captured
/// destination process. XTest delivers to whatever window the server has
/// focused, so this check runs before every chunk of typed text.
pub fn verify_focus(pid: u32) -> Result<(), String> {
    with_session(|session| {
        let mut focus = 0;
        let mut revert = 0;
        // SAFETY: outputs are initialized locals on the owned connection.
        unsafe { (session.xlib.XGetInputFocus)(session.display, &mut focus, &mut revert) };
        if focus == 0 || focus == POINTER_ROOT {
            return Err("No window is focused for keyboard delivery.".into());
        }
        let mut window = focus;
        for _ in 0..24 {
            if window_pid(session, window) == Some(pid as i64) {
                return Ok(());
            }
            match parent_of(session, window) {
                Some(parent) => window = parent,
                None => break,
            }
        }
        Err(
            "The focused X11 window does not belong to the dictation target; nothing was typed."
                .into(),
        )
    })
}

pub fn type_character(c: char) -> Result<(), String> {
    type_character_with(c, None::<fn() -> Result<(), String>>)
}

/// Reject a known unsupported terminal batch before typing its ASCII prefix.
/// Every character is still re-planned against fresh state at send time.
pub fn preflight_text(text: &str, can_acknowledge: bool) -> Result<(), String> {
    keyboard_allowed()?;
    with_session(|session| {
        let map = read_keymap(session)?;
        validate_batch(text, |character| {
            can_acknowledge || matches!(plan_typing(keysym_for(character), &map), Plan::Key { .. })
        })?;
        if can_acknowledge
            && text
                .chars()
                .any(|c| matches!(plan_typing(keysym_for(c), &map), Plan::Remap { .. }))
        {
            let min = map.first().ok_or("X11 keymap empty")?.0;
            let max = map.last().ok_or("X11 keymap empty")?.0;
            spare_keycode(session, min.into(), max.into())?;
        }
        Ok(())
    })
}

fn validate_batch(text: &str, mut supported: impl FnMut(char) -> bool) -> Result<(), String> {
    if text.chars().count() > 64 {
        return Err("Keyboard batch exceeds 64 characters.".into());
    }
    if text.chars().any(|c| c.is_control() || !supported(c)) {
        return Err("X11 batch contains a character that requires destination acknowledgement; no keys from this batch were sent.".into());
    }
    Ok(())
}

/// Keep a temporary Unicode mapping alive until the bound field confirms the
/// character. XSync only confirms server processing, not client consumption.
pub fn type_character_confirmed(
    c: char,
    acknowledge: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    type_character_with(c, Some(acknowledge))
}

fn type_character_with(
    c: char,
    acknowledge: Option<impl FnOnce() -> Result<(), String>>,
) -> Result<(), String> {
    // Reject control characters without probing or connecting to a display.
    if c.is_control() {
        return Err("Control character refused.".into());
    }
    keyboard_allowed()?;
    let keysym = keysym_for(c);
    with_session(|session| {
        let plan = plan_typing(keysym, &read_keymap(session)?);
        match plan {
            Plan::Key { keycode, shift } => type_key(session, keycode, shift),
            Plan::Remap { keysym } => type_by_remap(session, keysym, acknowledge.ok_or("X11 cannot safely remap Unicode without destination acknowledgement; transcript retained.")?),
        }
    })
}

fn type_key(session: &Session, code: u8, shift: bool) -> Result<(), String> {
    let tap = || {
        let down = press(session, code, true);
        let up = press(session, code, false);
        down.and(up)
    };
    if !shift {
        return tap();
    }
    // SAFETY: only reads the owned connection's modifier keycode.
    let shift = unsafe { (session.xlib.XKeysymToKeycode)(session.display, XK_SHIFT_L) };
    if shift == 0 {
        return Err("X11 keyboard has no usable Shift key.".into());
    }
    let down = press(session, shift, true);
    let typed = down.and_then(|()| tap());
    let up = press(session, shift, false);
    typed.and(up)
}

/// Use only an unmapped, currently unpressed keycode. Never overwrite a real
/// shortcut key just because it happens to be the highest keycode.
fn spare_keycode(session: &Session, min: i32, max: i32) -> Result<u8, String> {
    let mut per_code = 0;
    // SAFETY: range is validated by the caller; returned allocation is freed.
    let symbols = unsafe {
        (session.xlib.XGetKeyboardMapping)(session.display, min as u8, max - min + 1, &mut per_code)
    };
    if symbols.is_null() {
        return Err("The keyboard map is unreadable.".into());
    }
    let result = if (1..=256).contains(&per_code) {
        let mut pressed = [0; 32];
        // SAFETY: XQueryKeymap writes exactly 32 bytes; key rows are within the
        // count*per_code allocation returned by XGetKeyboardMapping.
        unsafe {
            (session.xlib.XQueryKeymap)(session.display, pressed.as_mut_ptr());
            (min..=max)
                .rev()
                .find(|code| {
                    let row = std::slice::from_raw_parts(
                        symbols.add(((code - min) * per_code) as usize),
                        per_code as usize,
                    );
                    row.iter().all(|symbol| *symbol == 0)
                        && (pressed[*code as usize / 8] as u8) & (1 << (*code % 8)) == 0
                })
                .map(|code| code as u8)
        }
    } else {
        None
    };
    // SAFETY: sole owner of the returned mapping allocation.
    unsafe {
        (session.xlib.XFree)(symbols.cast());
    }
    result.ok_or_else(|| {
        "No unused X11 keycode is available for Unicode; transcript retained.".into()
    })
}

struct TemporaryMapping<'a> {
    session: &'a Session,
    code: u8,
    original: Vec<xlib::XID>,
    installed: Vec<xlib::XID>,
    active: bool,
}

fn mapping_row(session: &Session, code: u8) -> Result<Vec<xlib::XID>, String> {
    let mut count = 0;
    // SAFETY: one server-valid keycode; copy the owned allocation, then free it.
    let symbols =
        unsafe { (session.xlib.XGetKeyboardMapping)(session.display, code, 1, &mut count) };
    if symbols.is_null() {
        return Err("The keyboard mapping could not be read.".into());
    }
    let result = if (1..=256).contains(&count) {
        Ok(unsafe { std::slice::from_raw_parts(symbols, count as usize) }.to_vec())
    } else {
        Err("The keyboard mapping size is invalid.".into())
    };
    unsafe {
        (session.xlib.XFree)(symbols.cast());
    }
    result
}

fn same_mapping(left: &[xlib::XID], right: &[xlib::XID]) -> bool {
    let trimmed = |values: &[xlib::XID]| {
        values
            .iter()
            .rposition(|symbol| *symbol != 0)
            .map_or(0, |last| last + 1)
    };
    left[..trimmed(left)] == right[..trimmed(right)]
}

impl TemporaryMapping<'_> {
    fn restore(&mut self) -> Result<(), String> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        if !same_mapping(&mapping_row(self.session, self.code)?, &self.installed) {
            return Err(
                "X11 mapping changed during delivery; a newer mapping was not overwritten.".into(),
            );
        }
        // SAFETY: original is an owned row; the X server copies it during call.
        unsafe {
            (self.session.xlib.XChangeKeyboardMapping)(
                self.session.display,
                self.code as i32,
                self.original.len() as i32,
                self.original.as_mut_ptr(),
                1,
            );
        }
        sync(self.session);
        Ok(())
    }
}

impl Drop for TemporaryMapping<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn type_by_remap(
    session: &Session,
    keysym: xlib::XID,
    acknowledge: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut min = 0;
    let mut max = 0;
    // SAFETY: outputs are initialized locals on the owned connection.
    unsafe { (session.xlib.XDisplayKeycodes)(session.display, &mut min, &mut max) };
    if !(8..=255).contains(&min) || !(min..=255).contains(&max) {
        return Err("The keyboard map is unavailable.".into());
    }
    let spare = spare_keycode(session, min, max)?;
    let original = mapping_row(session, spare)?;
    let mut bind = [keysym];
    // SAFETY: bind is an owned array valid for the call; the server makes
    // its own copies of the mapping data.
    unsafe {
        (session.xlib.XChangeKeyboardMapping)(
            session.display,
            spare as i32,
            1,
            bind.as_mut_ptr(),
            1,
        )
    };
    sync(session);
    let mut mapping = TemporaryMapping {
        session,
        code: spare,
        original,
        installed: vec![keysym],
        active: true,
    };
    mapping.installed = mapping_row(session, spare)?;
    // A remapped letter is still affected by CapsLock. Translate the newly
    // installed key using fresh XKB state before choosing whether to hold Shift.
    let typed = (|| {
        let rows = read_keymap(session)?;
        let row = rows
            .into_iter()
            .find(|(code, _, _)| *code == spare)
            .ok_or("Temporary X11 key disappeared")?;
        match plan_typing(keysym, &[row]) {
            Plan::Key { keycode, shift } => type_key(session, keycode, shift)?,
            Plan::Remap { .. } => {
                return Err(
                    "Current X11 lock/layout state cannot produce the Unicode character.".into(),
                );
            }
        }
        acknowledge()
    })();
    let restored = mapping.restore();
    match (typed, restored) {
        (Err(error), Err(cleanup)) => Err(format!("{error}; {cleanup}")),
        (Err(error), _) => Err(error),
        (Ok(()), restored) => restored,
    }
}

#[cfg(test)]
pub(super) fn fixture_mapping() -> Result<Vec<Vec<xlib::XID>>, String> {
    with_session(|session| {
        let (mut min, mut max) = (0, 0);
        unsafe {
            (session.xlib.XDisplayKeycodes)(session.display, &mut min, &mut max);
        }
        (min..=max)
            .map(|code| {
                mapping_row(session, code as u8).map(|mut row| {
                    while row.last() == Some(&0) {
                        row.pop();
                    }
                    row
                })
            })
            .collect()
    })
}

#[cfg(test)]
pub(super) struct FixtureCapsLock {
    previous: bool,
}
#[cfg(test)]
impl FixtureCapsLock {
    /// Test driver only; call after binding the nonce-named disposable target.
    pub(super) fn enable() -> Result<Self, String> {
        with_session(|session| {
            let state = keyboard_state(session)?;
            let previous = state.locked_mods as u32 & xlib::LockMask != 0;
            if unsafe {
                (session.xlib.XkbLockModifiers)(
                    session.display,
                    0x100,
                    xlib::LockMask,
                    xlib::LockMask,
                )
            } == 0
            {
                return Err("Could not set fixture CapsLock".into());
            }
            sync(session);
            Ok(Self { previous })
        })
    }
}
#[cfg(test)]
impl Drop for FixtureCapsLock {
    fn drop(&mut self) {
        let _ = with_session(|session| {
            unsafe {
                (session.xlib.XkbLockModifiers)(
                    session.display,
                    0x100,
                    xlib::LockMask,
                    if self.previous { xlib::LockMask } else { 0 },
                );
            }
            sync(session);
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoration_does_not_match_a_newer_mapping() {
        assert!(same_mapping(&[0x61, 0, 0], &[0x61]));
        assert!(!same_mapping(&[0x61, 0x62], &[0x61]));
        assert!(!same_mapping(&[0x62], &[0x61]));
        assert!(same_mapping(&[0, 0], &[]));
    }

    #[test]
    fn keyboard_state_matches_xkb_native_abi() {
        assert_eq!(std::mem::size_of::<KeyboardState>(), 18);
        assert_eq!(std::mem::offset_of!(KeyboardState, locked_group), 1);
        assert_eq!(std::mem::offset_of!(KeyboardState, mods), 6);
        assert_eq!(std::mem::offset_of!(KeyboardState, latched_mods), 8);
        assert_eq!(std::mem::offset_of!(KeyboardState, locked_mods), 9);
        assert_eq!(std::mem::offset_of!(KeyboardState, ptr_buttons), 16);
    }

    #[test]
    fn bounded_preflight_rejects_unsupported_suffix_before_output() {
        assert!(validate_batch("hello", |c| c.is_ascii()).is_ok());
        assert!(validate_batch("hello 世界", |c| c.is_ascii()).is_err());
        assert!(validate_batch("hello\n", |_| true).is_err());
        assert!(validate_batch(&"a".repeat(65), |_| true).is_err());
        assert!(validate_batch(&"é".repeat(64), |_| true).is_ok());
    }

    #[test]
    fn unicode_keysyms_follow_the_x11_encoding() {
        assert_eq!(keysym_for('a'), 0x61);
        // Latin-1 keeps its code point as the keysym.
        assert_eq!(keysym_for('É'), 0xc9);
        // Above Latin-1 the Unicode keysym plane applies.
        assert_eq!(keysym_for('€'), 0x0100_20ac);
        assert_eq!(keysym_for('世'), 0x0100_4e16);
    }

    #[test]
    fn planning_prefers_existing_keys_and_reports_shift() {
        let keymap = vec![
            (38u8, 0x0061, 0x0041), // a / A
            (11, 0x0031, 0x0021),   // 1 / !
        ];
        assert_eq!(
            plan_typing(0x0061, &keymap),
            Plan::Key {
                keycode: 38,
                shift: false
            }
        );
        assert_eq!(
            plan_typing(0x0041, &keymap),
            Plan::Key {
                keycode: 38,
                shift: true
            }
        );
        assert_eq!(
            plan_typing(0x0100_00e9, &keymap),
            Plan::Remap {
                keysym: 0x0100_00e9
            }
        );
    }

    #[test]
    fn typing_requires_explicit_consent_and_refuses_control_characters() {
        let refused = check_keyboard_access(false, || {
            panic!("Unconsented input must not probe the display")
        })
        .unwrap_err();
        assert!(refused.contains("X11 keyboard delivery"), "{refused}");
        // These calls must not depend on consent or an available display, and
        // must never synthesize input, even when other tests run in parallel.
        for c in ['\n', '\r', '\t', '\u{1b}', '\0'] {
            let control = type_character(c).unwrap_err();
            assert!(control.contains("Control character refused"), "{control}");
        }
    }

    #[test]
    fn capture_gate_names_the_setting_and_missing_extension() {
        assert!(
            check_keyboard_access(false, || true)
                .unwrap_err()
                .contains("Settings")
        );
        let unavailable = check_keyboard_access(true, || false).unwrap_err();
        assert!(unavailable.contains("XTest"), "{unavailable}");
        assert!(check_keyboard_access(true, || true).is_ok());
    }
}
