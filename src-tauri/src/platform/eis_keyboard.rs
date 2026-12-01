//! A sender-only keyboard on the explicitly granted RemoteDesktop session.
//! Compositor modifier updates are independent of accelerator release events.
use reis::{
    PendingRequestResult, ei,
    event::{Device, DeviceCapability, EiEvent, EiEventConverter},
    handshake::EiHandshaker,
};
use std::{
    fs::File,
    io::Read,
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    sync::mpsc::{Receiver, Sender, channel},
};
use xkbcommon::xkb;

const START_TIMEOUT: Duration = Duration::from_secs(3);
const KEY_TIMEOUT: Duration = Duration::from_millis(400);
const MAX_KEYMAP: u32 = 1024 * 1024;

struct KeyRequest {
    operation: KeyOperation,
    expires: Instant,
    reply: mpsc::SyncSender<Result<(), String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialKey {
    Return,
    ShiftReturn,
    BackSpace,
}

enum KeyOperation {
    Character(char),
    Special(SpecialKey),
    Preflight(String),
}

pub struct Keyboard {
    requests: Sender<KeyRequest>,
    blocked: Arc<AtomicBool>,
}

impl Keyboard {
    pub fn start(fd: OwnedFd) -> Result<Self, String> {
        let (requests, rx) = channel(1);
        let blocked = Arc::new(AtomicBool::new(true));
        let worker_blocked = blocked.clone();
        let (ready, started) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("wayland-eis-keyboard".into())
            .spawn(move || {
                let result = tauri::async_runtime::block_on(run(fd, rx, &worker_blocked, &ready));
                worker_blocked.store(true, Ordering::Release);
                if let Err(error) = result {
                    let _ = ready.try_send(Err(error));
                    crate::app::trace(format_args!("desktop EIS keyboard stopped"));
                }
            })
            .map_err(|e| e.to_string())?;
        started
            .recv_timeout(START_TIMEOUT + Duration::from_millis(100))
            .map_err(|_| "The compositor did not report keyboard state over EIS.")??;
        Ok(Self { requests, blocked })
    }

    pub fn ready(&self) -> bool {
        !self.requests.is_closed()
    }

    pub fn blocked(&self) -> bool {
        !self.ready() || self.blocked.load(Ordering::Acquire)
    }

    pub fn type_character(&self, character: char) -> Result<(), String> {
        self.request(KeyOperation::Character(character))
    }

    pub fn press_special(&self, key: SpecialKey) -> Result<(), String> {
        self.request(KeyOperation::Special(key))
    }

    pub fn preflight_text(&self, text: &str) -> Result<(), String> {
        if text.chars().count() > 64 {
            return Err("Keyboard batch exceeds 64 characters.".into());
        }
        self.request(KeyOperation::Preflight(text.into()))
    }

    fn request(&self, operation: KeyOperation) -> Result<(), String> {
        let (reply, ack) = mpsc::sync_channel(1);
        self.requests
            .try_send(KeyRequest {
                operation,
                expires: Instant::now() + KEY_TIMEOUT,
                reply,
            })
            .map_err(|_| "Wayland keyboard delivery disconnected or is busy.")?;
        ack.recv_timeout(KEY_TIMEOUT).map_err(
            |_| "Wayland keyboard delivery was not acknowledged. No retry was attempted.",
        )?
    }
}

#[derive(Clone, Copy)]
struct Modifiers {
    depressed: u32,
    latched: u32,
    locked: u32,
    group: u32,
}

struct SeatKeyboard {
    device: Device,
    keymap: xkb::Keymap,
    modifiers: Option<Modifiers>,
    resumed: bool,
    emulating: bool,
}

impl SeatKeyboard {
    fn new(device: Device) -> Result<Self, String> {
        let source = device
            .keymap()
            .ok_or("Wayland did not supply a keyboard layout.")?;
        if source.type_ != ei::keyboard::KeymapType::Xkb || !(1..=MAX_KEYMAP).contains(&source.size)
        {
            return Err("Wayland supplied an unsupported keyboard layout.".into());
        }
        let mut bytes = Vec::with_capacity(source.size as usize);
        File::from(source.fd.try_clone().map_err(|e| e.to_string())?)
            .take(source.size.into())
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() != source.size as usize {
            return Err("Wayland keyboard layout was incomplete.".into());
        }
        if bytes.last() == Some(&0) {
            bytes.pop();
        }
        if bytes.contains(&0) {
            return Err("Wayland supplied an invalid keyboard layout.".into());
        }
        let map = String::from_utf8(bytes).map_err(|_| "Wayland keyboard layout was not UTF-8.")?;
        let keymap =
            xkb::Keymap::new_from_string(&xkb::Context::new(0), map, xkb::KEYMAP_FORMAT_TEXT_V1, 0)
                .ok_or("Wayland keyboard layout could not be read.")?;
        Ok(Self {
            device,
            keymap,
            modifiers: None,
            resumed: false,
            emulating: false,
        })
    }

    fn clear(&self) -> bool {
        self.resumed
            && self
                .modifiers
                .is_some_and(|mods| modifiers_clear(&self.keymap, mods))
    }
}

fn modifiers_clear(keymap: &xkb::Keymap, mods: Modifiers) -> bool {
    let harmless_locks = [xkb::MOD_NAME_CAPS, xkb::MOD_NAME_NUM, "NumLock"]
        .iter()
        .fold(0, |mask, name| mask | mod_mask(keymap, name));
    mods.depressed == 0
        && mods.latched == 0
        && mods.locked & !harmless_locks == 0
        && mods.group < keymap.num_layouts()
}

fn plan_key(keymap: &xkb::Keymap, mods: Modifiers, character: char) -> Option<(u32, Vec<u32>)> {
    if character.is_control() || !modifiers_clear(keymap, mods) {
        return None;
    }
    let keys =
        || (keymap.min_keycode().raw().max(8)..=keymap.max_keycode().raw()).map(xkb::Keycode::new);
    let mut state = xkb::State::new(keymap);
    state.update_mask(0, 0, mods.locked, 0, 0, mods.group);
    if let Some(key) = keys().find(|key| state.key_get_utf32(*key) == character as u32) {
        return Some((key.raw() - 8, vec![]));
    }
    // Simulate the actual modifier keys, not a guessed Mod5 mask or Ctrl+Alt
    // chord. ISO_Level3_Shift (AltGr) is layout-dependent and is never replaced
    // with shortcut-prone Control/Alt synthesis.
    let shift = keys().find(|key| state.key_get_one_sym(*key) == xkb::Keysym::Shift_L);
    let level3 = keys().find(|key| state.key_get_one_sym(*key) == xkb::Keysym::ISO_Level3_Shift);
    for combination in [vec![shift], vec![level3], vec![shift, level3]] {
        let Some(combination) = combination.into_iter().collect::<Option<Vec<_>>>() else {
            continue;
        };
        let mut simulated = xkb::State::new(keymap);
        simulated.update_mask(0, 0, mods.locked, 0, 0, mods.group);
        for key in &combination {
            simulated.update_key(*key, xkb::KeyDirection::Down);
        }
        if let Some(key) = keys().find(|key| simulated.key_get_utf32(*key) == character as u32) {
            return Some((
                key.raw() - 8,
                combination.iter().map(|key| key.raw() - 8).collect(),
            ));
        }
    }
    None
}

fn plan_special(
    keymap: &xkb::Keymap,
    mods: Modifiers,
    special: SpecialKey,
) -> Option<(u32, Vec<u32>)> {
    if !modifiers_clear(keymap, mods) {
        return None;
    }
    let keys =
        || (keymap.min_keycode().raw().max(8)..=keymap.max_keycode().raw()).map(xkb::Keycode::new);
    let mut state = xkb::State::new(keymap);
    state.update_mask(0, 0, mods.locked, 0, 0, mods.group);
    let target_sym = match special {
        SpecialKey::Return | SpecialKey::ShiftReturn => xkb::Keysym::Return,
        SpecialKey::BackSpace => xkb::Keysym::BackSpace,
    };
    let key = keys().find(|k| state.key_get_one_sym(*k) == target_sym)?;
    let extra = if special == SpecialKey::ShiftReturn {
        let shift = keys().find(|k| state.key_get_one_sym(*k) == xkb::Keysym::Shift_L)?;
        vec![shift.raw() - 8]
    } else {
        vec![]
    };
    Some((key.raw() - 8, extra))
}

fn mod_mask(keymap: &xkb::Keymap, name: &str) -> u32 {
    1u32.checked_shl(keymap.mod_get_index(name)).unwrap_or(0)
}

fn validate_text(keymap: &xkb::Keymap, modifiers: Modifiers, text: &str) -> Result<(), String> {
    if text.chars().count() > 64 {
        return Err("Keyboard batch exceeds 64 characters.".into());
    }
    if text
        .chars()
        .any(|c| plan_key(keymap, modifiers, c).is_none())
    {
        return Err("The active Wayland layout cannot type this batch; no keys from this batch were sent. Transcript retained.".into());
    }
    Ok(())
}

// Re-arm read readiness even if a socket read produced only a partial event.
// Returning Pending immediately after clearing readiness can miss the wakeup.
async fn read_event(socket: &AsyncFd<ei::Context>) -> Result<ei::Event, String> {
    loop {
        if let Some(event) = socket.get_ref().pending_event() {
            return match event {
                PendingRequestResult::Request(event) => Ok(event),
                _ => Err("Invalid Wayland EIS event.".into()),
            };
        }
        let mut ready = socket.readable().await.map_err(|e| e.to_string())?;
        socket.get_ref().read().map_err(|e| e.to_string())?;
        ready.clear_ready();
    }
}

struct Link {
    socket: AsyncFd<ei::Context>,
    events: EiEventConverter,
    keyboard: Option<SeatKeyboard>,
    owner: Option<reis::event::Seat>,
    sequence: u32,
}

impl Link {
    async fn connect(fd: OwnedFd) -> Result<Self, String> {
        let context = ei::Context::new(UnixStream::from(fd)).map_err(|e| e.to_string())?;
        // SAFETY: the reis context owns the UnixStream in a shared backend;
        // its descriptor stays open and unchanged until the context is dropped.
        let socket = unsafe { AsyncFd::register_with_interest(context, Interest::READABLE) }
            .map_err(|e| e.to_string())?;
        let mut handshake = EiHandshaker::new("Arxell Speak", ei::handshake::ContextType::Sender);
        let hello = loop {
            if let Some(hello) = handshake
                .handle_event(read_event(&socket).await?)
                .map_err(|e| e.to_string())?
            {
                break hello;
            }
        };
        let events = EiEventConverter::new(socket.get_ref(), hello);
        Ok(Self {
            socket,
            events,
            keyboard: None,
            owner: None,
            sequence: 0,
        })
    }

    fn handle(
        &mut self,
        event: ei::Event,
        blocked: &AtomicBool,
    ) -> Result<Option<ei::Callback>, String> {
        let callback = match &event {
            ei::Event::Callback(callback, ei::callback::Event::Done { .. }) => {
                Some(callback.clone())
            }
            _ => None,
        };
        self.events.handle_event(event).map_err(|e| e.to_string())?;
        while let Some(event) = self.events.next_event() {
            match event {
                EiEvent::Disconnected(_) => return Err("Wayland EIS disconnected.".into()),
                EiEvent::SeatAdded(evt) if self.owner.is_none() => {
                    evt.seat
                        .bind_capabilities(DeviceCapability::Keyboard.into());
                    self.owner = Some(evt.seat);
                    self.events
                        .connection()
                        .flush()
                        .map_err(|e| e.to_string())?;
                }
                EiEvent::DeviceAdded(evt)
                    if evt.device.has_capability(DeviceCapability::Keyboard) =>
                {
                    if self.keyboard.is_some() {
                        return Err("Wayland offered multiple emulated keyboard devices.".into());
                    }
                    self.keyboard = Some(SeatKeyboard::new(evt.device)?);
                }
                EiEvent::DeviceRemoved(evt)
                    if self
                        .keyboard
                        .as_ref()
                        .is_some_and(|k| k.device == evt.device) =>
                {
                    self.keyboard = None
                }
                EiEvent::DevicePaused(evt) => {
                    if let Some(k) = self.keyboard.as_mut().filter(|k| k.device == evt.device) {
                        k.resumed = false;
                        k.emulating = false;
                    }
                }
                EiEvent::DeviceResumed(evt) => {
                    if let Some(k) = self.keyboard.as_mut().filter(|k| k.device == evt.device) {
                        k.resumed = true;
                    }
                }
                EiEvent::KeyboardModifiers(evt) => {
                    if let Some(k) = self.keyboard.as_mut().filter(|k| k.device == evt.device) {
                        k.modifiers = Some(Modifiers {
                            depressed: evt.depressed,
                            latched: evt.latched,
                            locked: evt.locked,
                            group: evt.group,
                        });
                    }
                }
                _ => {}
            }
        }
        blocked.store(
            !self.keyboard.as_ref().is_some_and(SeatKeyboard::clear),
            Ordering::Release,
        );
        Ok(callback)
    }

    async fn sync(&mut self, blocked: &AtomicBool) -> Result<(), String> {
        let connection = self.events.connection();
        let callback = connection.connection().sync(1);
        connection.flush().map_err(|e| e.to_string())?;
        loop {
            let event = read_event(&self.socket).await?;
            if self.handle(event, blocked)?.as_ref() == Some(&callback) {
                return Ok(());
            }
        }
    }

    fn send(&mut self, request: &KeyRequest) -> Result<(), String> {
        if Instant::now() >= request.expires {
            return Err("Wayland keyboard request expired before typing.".into());
        }
        let k =
            self.keyboard.as_mut().filter(|k| k.clear()).ok_or(
                "Keyboard modifiers are held or the compositor has not provided their state.",
            )?;
        let modifiers = k
            .modifiers
            .ok_or("Wayland keyboard state is not available.")?;
        let (key, modifiers) = match &request.operation {
            KeyOperation::Character(character) => plan_key(&k.keymap, modifiers, *character)
                .ok_or("The current Wayland keyboard layout cannot type a dictated character. Transcript retained in Arxell.")?,
            KeyOperation::Special(special) => plan_special(&k.keymap, modifiers, *special)
                .ok_or("The current Wayland keyboard layout cannot send that control key.")?,
            KeyOperation::Preflight(_) => return Err("Expected a key request.".into()),
        };
        let keyboard = k
            .device
            .interface::<ei::Keyboard>()
            .ok_or("Wayland keyboard was removed.")?;
        let connection = self.events.connection();
        if !k.emulating {
            self.sequence = self.sequence.wrapping_add(1);
            k.device
                .device()
                .start_emulating(connection.serial(), self.sequence);
            k.emulating = true;
        }
        let press = ei::keyboard::KeyState::Press;
        let release = ei::keyboard::KeyState::Released;
        let frame = |code, state| {
            keyboard.key(code, state);
            let time = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
            k.device.device().frame(
                connection.serial(),
                time.tv_sec as u64 * 1_000_000 + time.tv_nsec as u64 / 1_000,
            );
        };
        for modifier in &modifiers {
            frame(*modifier, press);
        }
        frame(key, press);
        frame(key, release);
        for modifier in modifiers.iter().rev() {
            frame(*modifier, release);
        }
        connection.flush().map_err(|e| e.to_string())
    }
}

async fn run(
    fd: OwnedFd,
    mut requests: Receiver<KeyRequest>,
    blocked: &AtomicBool,
    ready: &mpsc::SyncSender<Result<(), String>>,
) -> Result<(), String> {
    let mut link = tokio::time::timeout(START_TIMEOUT, async {
        let mut link = Link::connect(fd).await?;
        while !link
            .keyboard
            .as_ref()
            .is_some_and(|k| k.resumed && k.modifiers.is_some())
        {
            let event = read_event(&link.socket).await?;
            link.handle(event, blocked)?;
        }
        Ok::<_, String>(link)
    })
    .await
    .map_err(|_| "The compositor did not report keyboard modifiers over EIS.")??;
    ready
        .send(Ok(()))
        .map_err(|_| "The keyboard authorization request timed out.")?;
    loop {
        tokio::select! {
            biased;
            event = read_event(&link.socket) => { link.handle(event?, blocked)?; }
            request = requests.recv() => {
                let Some(request) = request else { return Ok(()); };
                let result = tokio::time::timeout_at(request.expires.into(), async {
                    // A round-trip checks current modifier updates before output.
                    // Another serializes our own Shift press/release with the next character.
                    link.sync(blocked).await?;
                    match &request.operation {
                        KeyOperation::Character(_) | KeyOperation::Special(_) => {
                            link.send(&request)?;
                            link.sync(blocked).await
                        }
                        KeyOperation::Preflight(text) => {
                            let keyboard = link.keyboard.as_ref().filter(|k| k.clear()).ok_or("Keyboard modifiers are held or keyboard state is unavailable.")?;
                            let modifiers = keyboard.modifiers.ok_or("Keyboard modifiers unavailable.")?;
                            validate_text(&keyboard.keymap, modifiers, text)
                        }
                    }
                }).await;
                match result {
                    Ok(result) => { let _ = request.reply.send(result); }
                    Err(_) => return Err("Wayland EIS keyboard request timed out.".into()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keymap(layout: &str) -> xkb::Keymap {
        xkb::Keymap::new_from_names(
            &xkb::Context::new(0),
            "evdev",
            "pc105",
            layout,
            "",
            Some(String::new()),
            0,
        )
        .expect("fixture layout")
    }

    const CLEAR: Modifiers = Modifiers {
        depressed: 0,
        latched: 0,
        locked: 0,
        group: 0,
    };

    #[test]
    fn preflight_is_bounded_and_checks_the_whole_batch_without_sending_keys() {
        let us = keymap("us");
        assert!(validate_text(&us, CLEAR, "ordinary words").is_ok());
        assert!(validate_text(&us, CLEAR, "ordinary words 世界").is_err());
        assert!(validate_text(&us, CLEAR, "hello\n").is_err());
        assert!(validate_text(&us, CLEAR, &"a".repeat(65)).is_err());
        assert!(validate_text(&keymap("de"), CLEAR, "@{}[]\\~€").is_ok());
    }

    #[test]
    fn only_types_printable_text_representable_in_the_active_layout() {
        let us = keymap("us");
        let (lower, no_shift) = plan_key(&us, CLEAR, 'a').unwrap();
        let (upper, shift) = plan_key(&us, CLEAR, 'A').unwrap();
        assert_eq!(lower, upper);
        assert!(no_shift.is_empty() && shift.len() == 1);
        let caps = Modifiers {
            locked: mod_mask(&us, xkb::MOD_NAME_CAPS),
            ..CLEAR
        };
        assert_eq!(plan_key(&us, caps, 'A'), Some((upper, vec![])));
        assert!(plan_key(&us, CLEAR, '\n').is_none());
        assert!(plan_key(&us, CLEAR, '世').is_none());
        assert!(plan_key(&keymap("fr"), CLEAR, 'é').is_some());
    }

    #[test]
    fn level_three_symbols_use_actual_layout_keys_not_control_alt_shortcuts() {
        let german = keymap("de");
        let mut used_level3 = false;
        for c in ['@', '{', '}', '[', ']', '\\', '~', '€'] {
            let (key, modifiers) = plan_key(&german, CLEAR, c).expect("German AltGr symbol");
            let mut state = xkb::State::new(&german);
            for modifier in modifiers {
                let code = xkb::Keycode::new(modifier + 8);
                used_level3 |= state.key_get_one_sym(code) == xkb::Keysym::ISO_Level3_Shift;
                assert!(matches!(
                    state.key_get_one_sym(code),
                    xkb::Keysym::Shift_L | xkb::Keysym::ISO_Level3_Shift
                ));
                state.update_key(code, xkb::KeyDirection::Down);
            }
            assert_eq!(state.key_get_utf32(xkb::Keycode::new(key + 8)), c as u32);
        }
        assert!(used_level3);
    }

    #[test]
    fn depressed_and_sticky_modifiers_block_keyboard_output() {
        let us = keymap("us");
        let ctrl = mod_mask(&us, xkb::MOD_NAME_CTRL);
        assert_ne!(ctrl, 0);
        for mods in [
            Modifiers {
                depressed: ctrl,
                ..CLEAR
            },
            Modifiers {
                latched: ctrl,
                ..CLEAR
            },
            Modifiers {
                locked: ctrl,
                ..CLEAR
            },
            Modifiers { group: 8, ..CLEAR },
        ] {
            assert!(plan_key(&us, mods, 'c').is_none());
        }
    }
}
