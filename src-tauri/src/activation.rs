//! Local commands never confer microphone or desktop permissions.
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Show,
    Toggle,
    Stop,
    Cancel,
}

/// A held shortcut owns only the session it successfully started. A late
/// release cannot stop a replacement UI/IPC session.
#[derive(Default)]
pub struct HoldState {
    session: Option<u64>,
}
impl HoldState {
    pub fn can_start(&self) -> bool {
        self.session.is_none()
    }
    pub fn started(&mut self, session: u64) {
        self.session = Some(session);
    }
    pub fn released(&mut self, current: u64) -> bool {
        self.session.take() == Some(current)
    }
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [] => Ok(Command::Show),
        [arg] => match arg.as_str() {
            "--toggle" => Ok(Command::Toggle),
            "--stop" => Ok(Command::Stop),
            "--cancel" => Ok(Command::Cancel),
            _ => Err("Expected --toggle, --stop, --cancel, or no arguments.".into()),
        },
        _ => Err("Pass at most one activation command.".into()),
    }
}

pub fn dispatch(app: &AppHandle, command: Command) -> Result<(), String> {
    let state = app.state::<crate::app::AppState>();
    if !state
        .activation_ready
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err("Arxell is still starting. Retry the command after setup finishes.".into());
    }
    let result = match command {
        Command::Show => {
            let window = app
                .get_webview_window("main")
                .ok_or("Main window unavailable")?;
            window
                .unminimize()
                .and_then(|_| window.show())
                .and_then(|_| window.set_focus())
                .map_err(|e| e.to_string())
        }
        Command::Toggle => {
            let running = state
                .session
                .lock()
                .map_err(|_| "Session lock failed")?
                .as_ref()
                .is_some_and(|s| s.running.load(std::sync::atomic::Ordering::Acquire));
            if running {
                crate::ui::stop_dictation(state)
            } else {
                crate::ui::start_dictation_from(app.clone(), state, false).map(|_| ())
            }
        }
        Command::Stop => crate::ui::stop_dictation(state),
        Command::Cancel => crate::ui::cancel_dictation(state),
    };
    if let Err(message) = &result {
        let _ = app.emit("shortcut-error", message);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_are_explicit_and_never_accept_extra_arguments() {
        assert_eq!(parse([]).unwrap(), Command::Show);
        for (arg, command) in [
            ("--toggle", Command::Toggle),
            ("--stop", Command::Stop),
            ("--cancel", Command::Cancel),
        ] {
            assert_eq!(parse([arg.into()]).unwrap(), command);
        }
        assert!(parse(["--toggle".into(), "--cancel".into()]).is_err());
        assert!(parse(["--unknown".into()]).is_err());
    }
    #[test]
    fn holds_deduplicate_and_late_releases_do_not_stop_replacement_sessions() {
        let mut hold = HoldState::default();
        assert!(hold.can_start());
        hold.started(1);
        assert!(!hold.can_start());
        assert!(!hold.released(2));
        assert!(hold.can_start());
        hold.started(3);
        assert!(hold.released(3));
        assert!(!hold.released(3));
    }
}
