//! Declare an assistive client interested in window activation. Chromium needs
//! this registration before it reliably exposes foreground/focus state. Merely
//! polling GetState does not activate the same toolkit accessibility behavior.
//! Only focus identity/state is retained, never window titles or field text.
use futures_util::StreamExt;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
use zbus::{
    MatchRule, MessageStream,
    blocking::{Proxy, connection::Builder},
    message::Type,
};

static STARTED: AtomicBool = AtomicBool::new(false);
static FOCUSED: Mutex<Option<(String, zbus::zvariant::OwnedObjectPath)>> = Mutex::new(None);
static ACTIVE_WINDOW: Mutex<Option<(String, zbus::zvariant::OwnedObjectPath)>> = Mutex::new(None);

pub(super) fn current() -> Option<(String, zbus::zvariant::OwnedObjectPath)> {
    FOCUSED.lock().ok().and_then(|value| value.clone())
}

pub(super) fn active_window() -> Option<(String, zbus::zvariant::OwnedObjectPath)> {
    ACTIVE_WINDOW.lock().ok().and_then(|value| value.clone())
}

fn observe(message: &zbus::Message) {
    if let Some((object, enabled)) = focus_event(message)
        && let Ok(mut focused) = FOCUSED.lock()
    {
        update_focus(&mut focused, object, enabled);
    }
    if let Some((object, active)) = window_event(message)
        && let Ok(mut window) = ACTIVE_WINDOW.lock()
    {
        update_focus(&mut window, object, active);
    }
}

fn window_event(
    message: &zbus::Message,
) -> Option<((String, zbus::zvariant::OwnedObjectPath), bool)> {
    let header = message.header();
    let interface = header.interface().map(|v| v.as_str()).unwrap_or("");
    let member = header.member().map(|v| v.as_str()).unwrap_or("");
    if interface != "org.a11y.atspi.Event.Window" {
        return None;
    }
    let active = match member {
        "Activate" => true,
        "Deactivate" | "Destroy" => false,
        _ => return None,
    };
    let (sender, path) = (header.sender()?, header.path()?);
    let object = (sender.as_str().to_owned(), path.to_owned().into());
    Some((object, active))
}

fn focus_event(
    message: &zbus::Message,
) -> Option<((String, zbus::zvariant::OwnedObjectPath), bool)> {
    let header = message.header();
    let interface = header.interface().map(|v| v.as_str()).unwrap_or("");
    let member = header.member().map(|v| v.as_str()).unwrap_or("");
    if !matches!(
        (interface, member),
        ("org.a11y.atspi.Event.Object", "StateChanged") | ("org.a11y.atspi.Event.Focus", "Focus")
    ) {
        return None;
    }
    type Body = (
        String,
        i32,
        i32,
        zbus::zvariant::OwnedValue,
        (String, zbus::zvariant::OwnedObjectPath),
    );
    let (detail, enabled, _, _, _) = message.body().deserialize::<Body>().ok()?;
    let focus_event = interface == "org.a11y.atspi.Event.Focus";
    if !focus_event && detail != "focused" {
        return None;
    }
    let (sender, path) = (header.sender()?, header.path()?);
    let object = (sender.as_str().to_owned(), path.to_owned().into());
    Some((object, focus_event || enabled != 0))
}

fn update_focus<T: PartialEq>(current: &mut Option<T>, object: T, enabled: bool) {
    if enabled {
        *current = Some(object);
    } else if current.as_ref() == Some(&object) {
        *current = None;
    }
}

pub fn start() -> Result<(), String> {
    if STARTED.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    let (ready, receiver) = mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name("desktop-focus".into())
        .spawn(move || {
            if let Err(error) = listen(&ready) {
                let _ = ready.send(Err(error));
            }
            STARTED.store(false, Ordering::Release);
            if let Ok(mut focused) = FOCUSED.lock() {
                *focused = None;
            }
            if let Ok(mut window) = ACTIVE_WINDOW.lock() {
                *window = None;
            }
        });
    if let Err(error) = spawned {
        STARTED.store(false, Ordering::Release);
        return Err(error.to_string());
    }
    receiver
        .recv_timeout(Duration::from_secs(2))
        .map_err(|e| e.to_string())?
}

fn listen(ready: &mpsc::SyncSender<Result<(), String>>) -> Result<(), String> {
    let runtime = tauri::async_runtime::handle();
    let _context = runtime.inner().enter();
    let session = Builder::session()
        .map_err(|e| e.to_string())?
        .method_timeout(Duration::from_millis(500))
        .build()
        .map_err(|e| e.to_string())?;
    let bus = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
        .map_err(|e| e.to_string())?;
    let address: String = bus.call("GetAddress", &()).map_err(|e| e.to_string())?;
    let connection = Builder::address(address.as_str())
        .map_err(|e| e.to_string())?
        .method_timeout(Duration::from_millis(500))
        .build()
        .map_err(|e| e.to_string())?;
    let rule = MatchRule::builder().msg_type(Type::Signal).build();
    let mut stream = tauri::async_runtime::block_on(MessageStream::for_match_rule(
        rule,
        connection.inner(),
        Some(64),
    ))
    .map_err(|e| e.to_string())?;
    let registry = Proxy::new(
        &connection,
        "org.a11y.atspi.Registry",
        "/org/a11y/atspi/registry",
        "org.a11y.atspi.Registry",
    )
    .map_err(|e| e.to_string())?;
    for event in [
        "window:activate",
        "window:deactivate",
        "window:destroy",
        "object:state-changed:focused",
        "focus",
    ] {
        let _: () = registry
            .call("RegisterEvent", &(event, Vec::<String>::new(), ""))
            .map_err(|e| e.to_string())?;
    }
    let _ = ready.send(Ok(()));
    while let Some(message) = tauri::async_runtime::block_on(stream.next()) {
        observe(&message.map_err(|e| e.to_string())?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn event_identity_comes_from_sender_and_path_not_untrusted_event_payload() {
        use zbus::zvariant::{OwnedObjectPath, OwnedValue};
        let message =
            zbus::Message::signal("/focused", "org.a11y.atspi.Event.Object", "StateChanged")
                .unwrap()
                .sender(":1.123")
                .unwrap()
                .build(&(
                    "focused",
                    1i32,
                    0i32,
                    OwnedValue::from(0i32),
                    (
                        "not-the-target",
                        OwnedObjectPath::try_from("/application").unwrap(),
                    ),
                ))
                .unwrap();
        let ((sender, path), enabled) = super::focus_event(&message).unwrap();
        assert_eq!(sender, ":1.123");
        assert_eq!(path.as_str(), "/focused");
        assert!(enabled);
    }
    #[test]
    fn delayed_blur_does_not_erase_a_new_focused_object() {
        let mut focus = None;
        super::update_focus(&mut focus, "first", true);
        super::update_focus(&mut focus, "second", true);
        super::update_focus(&mut focus, "first", false);
        assert_eq!(focus, Some("second"));
        super::update_focus(&mut focus, "second", false);
        assert_eq!(focus, None);
    }
    #[test]
    fn window_activate_and_deactivate_track_active_window() {
        use zbus::zvariant::OwnedObjectPath;
        let activate = zbus::Message::signal("/win/1", "org.a11y.atspi.Event.Window", "Activate")
            .unwrap()
            .sender(":1.55")
            .unwrap()
            .build(&())
            .unwrap();
        let deactivate =
            zbus::Message::signal("/win/1", "org.a11y.atspi.Event.Window", "Deactivate")
                .unwrap()
                .sender(":1.55")
                .unwrap()
                .build(&())
                .unwrap();
        let expected = (
            ":1.55".to_string(),
            OwnedObjectPath::try_from("/win/1").unwrap(),
        );
        assert_eq!(
            super::window_event(&activate),
            Some((expected.clone(), true))
        );
        assert_eq!(super::window_event(&deactivate), Some((expected, false)));
    }
}
