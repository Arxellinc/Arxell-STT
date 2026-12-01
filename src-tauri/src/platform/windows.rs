//! UI Automation focus/password checks plus Unicode SendInput. No clipboard,
//! virtual Enter, focus stealing, or elevation bypass. Requires Windows testing.
use crate::desktop::{WindowsFieldSnapshot, keyboard_text};
use std::{
    marker::PhantomData,
    mem::size_of,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Threading::{
                OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::{
            Accessibility::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
    core::Interface,
};
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
// COM initialization belongs to the OS thread that performed it. In
// particular, a Destination must not move its apartment guard to another thread.
struct Apartment(PhantomData<Rc<()>>);
impl Apartment {
    fn open() -> Result<Self, String> {
        // SAFETY: setup and delivery each own a dedicated MTA thread. Only a
        // successful initialization (including S_FALSE) creates a guard; never
        // uninitialize an apartment belonging to CPAL or another library.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(error)?;
        }
        Ok(Self(PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub struct Destination {
    automation: IUIAutomation,
    element: IUIAutomationElement,
    window: HWND,
    pid: u32,
    // Terminals use guarded keyboard delivery without UIA acknowledgement.
    field: Option<(Field, WindowsFieldSnapshot)>,
    failed: bool,
    _apartment: Apartment,
}
fn process(pid: u32) -> Result<String, String> {
    unsafe {
        let process =
            Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(error)?);
        let mut token = HANDLE::default();
        OpenProcessToken(process.0, TOKEN_QUERY, &mut token).map_err(error)?;
        let token = Handle(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut length = 0;
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        )
        .map_err(error)?;
        if elevation.TokenIsElevated != 0 {
            return Err("Elevated applications are not supported. Run both applications without administrator privileges.".into());
        }
        let mut path = [0u16; 32768];
        let mut length = path.len() as u32;
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &mut length,
        )
        .map_err(error)?;
        Ok(String::from_utf16_lossy(&path[..length as usize])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase())
    }
}
enum Field {
    Text(IUIAutomationTextPattern),
    Value(IUIAutomationValuePattern),
}
impl Field {
    fn snapshot(&self) -> Result<Option<WindowsFieldSnapshot>, String> {
        self.read_snapshot()
            .map_err(|e| format!("Could not verify the destination's text or caret: {e}"))
    }

    fn read_snapshot(&self) -> Result<Option<WindowsFieldSnapshot>, String> {
        unsafe {
            match self {
                Self::Text(pattern) => {
                    let ranges = pattern.GetSelection().map_err(error)?;
                    match ranges.Length().map_err(error)? {
                        0 => return Ok(None),
                        1 => {}
                        _ => return Err("Destination must have a single text caret.".into()),
                    }
                    let selection = ranges.GetElement(0).map_err(error)?;
                    if selection
                        .CompareEndpoints(
                            TextPatternRangeEndpoint_Start,
                            &selection,
                            TextPatternRangeEndpoint_End,
                        )
                        .map_err(error)?
                        != 0
                    {
                        return Err("Clear the destination selection before dictating.".into());
                    }
                    // Read the document and its prefix up to the caret in the
                    // same text model. UIA's character units are provider-
                    // defined, so derive a UTF-8 boundary from the prefix.
                    let range = pattern.DocumentRange().map_err(error)?;
                    let text =
                        String::try_from(range.GetText(-1).map_err(error)?).map_err(error)?;
                    range
                        .MoveEndpointByRange(
                            TextPatternRangeEndpoint_End,
                            &selection,
                            TextPatternRangeEndpoint_Start,
                        )
                        .map_err(error)?;
                    let prefix =
                        String::try_from(range.GetText(-1).map_err(error)?).map_err(error)?;
                    // The field may change between calls. Never accept a
                    // snapshot with evidence that the two reads disagreed.
                    Ok(text.starts_with(&prefix).then_some(WindowsFieldSnapshot {
                        text,
                        caret: Some(prefix.len()),
                    }))
                }
                Self::Value(pattern) => Ok(Some(WindowsFieldSnapshot {
                    text: String::try_from(pattern.CurrentValue().map_err(error)?)
                        .map_err(error)?,
                    caret: None,
                })),
            }
        }
    }
}
impl Destination {
    pub fn capture(allow_terminal: bool) -> Result<Self, String> {
        let apartment = Apartment::open()?;
        unsafe {
            let automation2: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).map_err(error)?;
            automation2.SetConnectionTimeout(300).map_err(error)?;
            automation2.SetTransactionTimeout(300).map_err(error)?;
            let automation: IUIAutomation = automation2.cast().map_err(error)?;
            let window = GetForegroundWindow();
            if window.0.is_null() {
                return Err("No foreground application.".into());
            }
            let element = automation.GetFocusedElement().map_err(error)?;
            let pid = element.CurrentProcessId().map_err(error)? as u32;
            if pid == std::process::id() {
                return Err("Click an external text field to bind desktop typing.".into());
            }
            let mut foreground_pid = 0;
            GetWindowThreadProcessId(window, Some(&mut foreground_pid));
            if foreground_pid != pid {
                return Err("Focused field is not in the foreground application.".into());
            }
            if element.CurrentIsPassword().map_err(error)?.as_bool() {
                return Err("Password fields are refused.".into());
            }
            if !element.CurrentIsEnabled().map_err(error)?.as_bool()
                || !element.CurrentHasKeyboardFocus().map_err(error)?.as_bool()
            {
                return Err("Destination is not enabled and focused.".into());
            }
            let executable = process(pid)?;
            let class = element
                .CurrentClassName()
                .map_err(error)?
                .to_string()
                .to_ascii_lowercase();
            let terminal = [
                "windowsterminal.exe",
                "openconsole.exe",
                "conhost.exe",
                "cmd.exe",
                "powershell.exe",
                "pwsh.exe",
                "wezterm-gui.exe",
                "alacritty.exe",
            ]
            .contains(&executable.as_str())
                || class.contains("termcontrol")
                || class.contains("xterm");
            if terminal && !allow_terminal {
                return Err("Enable terminal typing in Settings first.".into());
            }
            let field = if terminal {
                None
            } else {
                let value = element
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok();
                let editable = if let Some(value) = &value {
                    !value.CurrentIsReadOnly().map_err(error)?.as_bool()
                } else {
                    element
                        .GetCurrentPatternAs::<IUIAutomationTextEditPattern>(UIA_TextEditPatternId)
                        .is_ok()
                };
                if !editable {
                    return Err(
                        "The focused control does not expose a writable UI Automation text field."
                            .into(),
                    );
                }
                let field = if let Ok(pattern) =
                    element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                {
                    Field::Text(pattern)
                } else {
                    Field::Value(value.ok_or("The destination text cannot be verified.")?)
                };
                let expected = field
                    .snapshot()?
                    .ok_or("Destination text or cursor could not be verified.")?;
                Some((field, expected))
            };
            Ok(Self {
                automation,
                element,
                window,
                pid,
                field,
                failed: false,
                _apartment: apartment,
            })
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        self.check_focus()?;
        if let Some((field, expected)) = &self.field {
            let current = field
                .snapshot()?
                .ok_or("Destination text or cursor could not be verified.")?;
            expected.validate(&current)?;
        }
        Ok(())
    }

    fn check_focus(&self) -> Result<(), String> {
        unsafe {
            if self.failed || GetForegroundWindow() != self.window {
                return Err("Foreground application changed.".into());
            }
            let focused = self.focused_element()?;
            if !self.matches_element(&focused)?
                || focused.CurrentProcessId().map_err(error)? as u32 != self.pid
                || focused.CurrentIsPassword().map_err(error)?.as_bool()
                || !focused.CurrentHasKeyboardFocus().map_err(error)?.as_bool()
                || !focused.CurrentIsEnabled().map_err(error)?.as_bool()
                || GetForegroundWindow() != self.window
            {
                return Err("Destination focus changed or became secure or disabled.".into());
            }
            Ok(())
        }
    }
    fn focused_element(&self) -> Result<IUIAutomationElement, String> {
        unsafe { self.automation.GetFocusedElement() }
            .map_err(|e| format!("Windows UI Automation could not read keyboard focus: {e}"))
    }

    fn matches_element(&self, focused: &IUIAutomationElement) -> Result<bool, String> {
        unsafe { self.automation.CompareElements(&self.element, focused) }
            .map(|matched| matched.as_bool())
            .map_err(|e| format!("Windows UI Automation could not verify the bound field: {e}"))
    }

    pub fn insert(&mut self, text: &str, cancel: &AtomicBool) -> Result<(), String> {
        let result = self.insert_inner(text, cancel);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn insert_inner(&mut self, text: &str, cancel: &AtomicBool) -> Result<(), String> {
        self.validate()?;
        let text = keyboard_text(text);
        if text.is_empty() {
            return Ok(());
        }
        for c in text.chars() {
            if cancel.load(Ordering::Acquire) {
                return Err("Dictation cancelled. Already typed text was retained.".into());
            }
            // Revalidate focus for every character. Keep surrogate pairs together.
            unsafe {
                if GetForegroundWindow() != self.window {
                    return Err("The foreground application changed while typing.".into());
                }
                if !self.matches_element(&self.focused_element()?)? {
                    return Err("Focus moved away from the bound text field while typing.".into());
                }
                let mut utf16 = [0u16; 2];
                let mut inputs = Vec::new();
                for unit in c.encode_utf16(&mut utf16) {
                    for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
                        inputs.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wScan: *unit,
                                    dwFlags: flags,
                                    ..Default::default()
                                },
                            },
                        });
                    }
                }
                // The UIA call above can take time; recheck immediately
                // before sending anything to the foreground input queue.
                if cancel.load(Ordering::Acquire) {
                    return Err("Dictation cancelled. Already typed text was retained.".into());
                }
                if GetForegroundWindow() != self.window {
                    return Err("The foreground application changed while typing.".into());
                }
                if modifiers_down() {
                    return Err("A keyboard modifier was pressed while typing.".into());
                }
                let sent = SendInput(&inputs, size_of::<INPUT>() as i32);
                if sent != inputs.len() as u32 {
                    // Release any potentially pressed packet key. Do not replay text.
                    let releases: Vec<_> = inputs
                        .iter()
                        .copied()
                        .filter(|input| input.Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP))
                        .collect();
                    let _ = SendInput(&releases, size_of::<INPUT>() as i32);
                    return Err("Windows did not accept the complete Unicode input batch.".into());
                }
            }
        }
        if let Some((field, before)) = &self.field {
            // SendInput queues events; the provider can publish the value
            // before the caret advances. Poll observations only, never resend.
            let after = before.await_acknowledgement(&text, Duration::from_millis(500), || {
                if cancel.load(Ordering::Acquire) {
                    return Err("Dictation cancelled. Already typed text was retained.".into());
                }
                self.check_focus()?;
                field.snapshot()
            })?;
            self.check_focus()?;
            if let Some((_, expected)) = &mut self.field {
                *expected = after;
            }
        }
        Ok(())
    }

    fn send_vk(&self, vk: VIRTUAL_KEY) -> Result<(), String> {
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
        ];
        unsafe {
            let sent = SendInput(&inputs, size_of::<INPUT>() as i32);
            if sent != inputs.len() as u32 {
                let _ = SendInput(&inputs[1..], size_of::<INPUT>() as i32);
                return Err("Windows did not accept the key event.".into());
            }
        }
        Ok(())
    }

    pub fn submit(&mut self) -> Result<(), String> {
        if self.field.is_none() {
            return Err("Terminal submission is disabled. Press Enter yourself.".into());
        }
        self.check_focus()?;
        if modifiers_down() {
            return Err("A keyboard modifier was pressed before submit.".into());
        }
        self.send_vk(VIRTUAL_KEY(0x0D))
    }

    pub fn backspace(&mut self, count: usize, cancel: &AtomicBool) -> Result<(), String> {
        if count == 0 {
            return Ok(());
        }
        for _ in 0..count {
            if cancel.load(Ordering::Acquire) {
                return Err("Dictation cancelled.".into());
            }
            self.check_focus()?;
            if modifiers_down() {
                return Err("A keyboard modifier was pressed during delete.".into());
            }
            self.send_vk(VIRTUAL_KEY(0x08))?;
        }
        if let Some((field, expected)) = &mut self.field {
            std::thread::sleep(Duration::from_millis(30));
            if let Ok(Some(after)) = field.snapshot() {
                *expected = after;
            }
        }
        Ok(())
    }
}
pub fn modifiers_down() -> bool {
    unsafe {
        [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .any(|key| GetAsyncKeyState(key.0 as i32) < 0)
    }
}
pub fn status() -> super::DesktopStatus {
    super::DesktopStatus { supported: true, keyboard_ready: true, permission_required: false, platform: "Windows", message: "UI Automation + Unicode input. Password and elevated fields are refused. Windows hardware verification is still required.".into() }
}
pub fn prepare() -> Result<(), String> {
    // A runtime blocking-pool thread may already be STA: CPAL's WASAPI backend
    // keeps COM initialized in thread-local storage until that thread exits.
    // Do not change its mode or undo its initialization. Run the entire UIA
    // probe on a fresh OS thread instead; only its plain Result crosses back.
    std::thread::Builder::new()
        .name("windows-uia-setup".into())
        .spawn(verify_automation)
        .map_err(|e| format!("Could not start the Windows input setup thread: {e}"))?
        .join()
        .map_err(|_| "Windows input setup thread panicked.".to_string())?
}

fn verify_automation() -> Result<(), String> {
    let _apartment = Apartment::open()?;
    // The UIA interface is released before the apartment guard on this same
    // thread. No focus inspection, keyboard input or elevation is performed.
    let _automation: IUIAutomation2 =
        unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.map_err(error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{
        APTTYPE, APTTYPE_MAINSTA, APTTYPE_MTA, APTTYPE_STA, APTTYPEQUALIFIER,
        COINIT_APARTMENTTHREADED, CoGetApartmentType,
    };

    struct Sta;
    impl Sta {
        fn open() -> Self {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
            Self
        }
    }
    impl Drop for Sta {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    fn apartment_type() -> APTTYPE {
        let mut kind = APTTYPE::default();
        let mut qualifier = APTTYPEQUALIFIER::default();
        unsafe { CoGetApartmentType(&mut kind, &mut qualifier).unwrap() };
        kind
    }
    fn assert_sta() {
        assert!(matches!(apartment_type(), APTTYPE_STA | APTTYPE_MAINSTA));
    }
    fn assert_old_probe_conflicts() {
        // This is the old setup body, not a mocked HRESULT. It must reproduce
        // RPC_E_CHANGED_MODE on this STA thread, without disturbing its owner.
        let error = verify_automation().unwrap_err();
        assert!(error.contains("80010106"), "unexpected error: {error}");
        assert_sta();
    }

    #[test]
    fn desktop_setup_preserves_sta_and_survives_retries() {
        std::thread::spawn(|| {
            let _sta = Sta::open();
            assert_old_probe_conflicts();
            for _ in 0..3 {
                super::super::prepare_with_parent("").unwrap();
                assert_sta();
            }
            assert_old_probe_conflicts();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn desktop_setup_after_cpal_on_reused_blocking_thread() {
        // CPAL caches its enumerator process-wide. Isolate this regression so
        // another audio test cannot initialize it first on a different thread.
        const CHILD: &str = "ARXELL_TEST_COM_POOL_CHILD";
        if std::env::var(CHILD).as_deref() != Ok("1") {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "platform::windows::tests::desktop_setup_after_cpal_on_reused_blocking_thread",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "CPAL/COM child regression failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        // Device lookup initializes CPAL's real thread-local STA; it does not
        // record audio or request microphone permission, and no device is
        // required. A one-thread pool deterministically reproduces setup reuse.
        use cpal::traits::HostTrait;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .thread_keep_alive(Duration::from_secs(60))
            .build()
            .unwrap();
        runtime.block_on(async {
            let microphone_thread = tokio::task::spawn_blocking(|| {
                drop(cpal::default_host().default_input_device());
                assert_sta();
                std::thread::current().id()
            })
            .await
            .unwrap();
            tokio::task::spawn_blocking(move || {
                assert_eq!(std::thread::current().id(), microphone_thread);
                assert_old_probe_conflicts();
                for _ in 0..3 {
                    super::super::prepare_with_parent("").unwrap();
                    assert_sta();
                }
            })
            .await
            .unwrap();
        });
    }

    #[test]
    fn mta_reference_counts_are_balanced_and_caller_is_preserved() {
        std::thread::spawn(|| {
            let outer = Apartment::open().unwrap();
            {
                let _nested = Apartment::open().unwrap(); // S_FALSE also needs balancing.
                prepare().unwrap();
            }
            assert_eq!(apartment_type(), APTTYPE_MTA);
            drop(outer);
            // Succeeds only if both of our MTA initialization references were
            // released. This is our fresh test thread, never a foreign owner.
            let _sta = Sta::open();
            assert_sta();
        })
        .join()
        .unwrap();
    }
}
