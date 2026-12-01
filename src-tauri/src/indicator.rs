//! Background control without opening/focusing a window during dictation.
use tauri::{
    AppHandle, Manager,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

pub fn install(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    // The upstream Linux tray dependency panics when its dynamically loaded
    // indicator library is absent. Probe first: background feedback must never
    // make an otherwise usable dictation app fail before CPU/model fallback.
    #[cfg(target_os = "linux")]
    let _runtime = ["libayatana-appindicator3.so.1", "libappindicator3.so.1"]
        .into_iter()
        .find_map(|name| {
            // SAFETY: load the same installed native ABI used by tray-icon;
            // no symbols are called and the handle stays alive during install.
            unsafe { libloading::Library::new(name) }.ok()
        })
        .ok_or("No Linux tray indicator runtime; window title and CLI controls remain available")?;
    let show = MenuItem::with_id(app, "show", "Open Arxell Speak", true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop", "Stop dictation", true, None::<&str>)?;
    let cancel = MenuItem::with_id(app, "cancel", "Cancel dictation", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Arxell Speak", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &stop, &cancel, &quit])?;
    let mut builder = TrayIconBuilder::with_id("voice-status")
        .tooltip("Arxell Speak · idle")
        .menu(&menu)
        .on_menu_event(|app, event| {
            let command = match event.id.as_ref() {
                "show" => crate::activation::Command::Show,
                "stop" => crate::activation::Command::Stop,
                "cancel" => crate::activation::Command::Cancel,
                "quit" => {
                    app.exit(0);
                    return;
                }
                _ => return,
            };
            let _ = crate::activation::dispatch(app, command);
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn version_window_title() -> String {
    format!("{} v{}", crate::app::APP_NAME, crate::app::VERSION)
}

pub fn init_window_title(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_title(&version_window_title());
    }
}

pub fn update(app: &AppHandle, status: &str) {
    // Status only: never put transcript/field contents in shell metadata.
    let label = format!("Arxell Speak · {status}");
    if let Some(tray) = app.tray_by_id("voice-status") {
        let _ = tray.set_tooltip(Some(&label));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_title_includes_app_name_and_version() {
        assert_eq!(
            version_window_title(),
            format!("{} v{}", crate::app::APP_NAME, crate::app::VERSION)
        );
    }
}
