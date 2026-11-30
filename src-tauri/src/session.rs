//! The host owns session lifecycle. UI, shortcuts and local IPC use this same
//! controller; adapters cannot start a second microphone or bypass readiness.
use crate::{
    app::{AppState, SessionHandle},
    live::SessionOptions,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tauri::AppHandle;

pub fn start(app: AppHandle, state: &AppState, options: SessionOptions) -> Result<u64, String> {
    let mut slot = state.session.lock().map_err(|_| "Session lock failed")?;
    if state.shortcut_capture.load(Ordering::Acquire) {
        return Err("Finish recording the shortcut before starting dictation.".into());
    }
    if slot
        .as_ref()
        .is_some_and(|handle| handle.running.load(Ordering::Acquire))
    {
        return Err("dictation is already running".into());
    }
    // Complete the old worker before allocating a new session ID, so no stale
    // final/delivery events can be attributed to a replacement session.
    if let Some(handle) = slot.take() {
        let _ = handle.thread.join();
    }
    let settings = state
        .settings
        .lock()
        .map_err(|_| "Settings lock failed")?
        .clone();
    settings.validate()?;
    crate::setup::ensure_ready(state, &settings)?;
    let stop = Arc::new(AtomicBool::new(false));
    let cancel = Arc::new(AtomicBool::new(false));
    let abort = crate::engine::CancelToken::new();
    let running = Arc::new(AtomicBool::new(true));
    {
        let api = state.api.lock().map_err(|_| "API lock failed")?;
        state.interactive_wanted.store(true, Ordering::Release);
        if let Some(api) = api.as_ref() {
            api.preempt();
        }
    }
    let id = state.next_session.fetch_add(1, Ordering::AcqRel) + 1;
    let cancel_registered = crate::shortcuts::register_cancel(&app, &settings.cancel_key);
    let cancel_key = settings.cancel_key.clone();
    let (worker_stop, worker_cancel, worker_abort, worker_running) =
        (stop.clone(), cancel.clone(), abort.clone(), running.clone());
    let handle = app.clone();
    let thread = std::thread::Builder::new()
        .name("dictation".into())
        .stack_size(crate::engine::ENGINE_THREAD_STACK_BYTES)
        .spawn(move || {
            crate::live::run(
                handle,
                worker_stop,
                worker_cancel,
                worker_abort,
                worker_running,
                settings,
                cancel_registered,
                options,
            )
        })
        .map_err(|e| {
            state.interactive_wanted.store(false, Ordering::Release);
            if cancel_registered {
                crate::shortcuts::unregister_cancel(&app, &cancel_key);
            }
            e.to_string()
        })?;
    *slot = Some(SessionHandle {
        stop,
        cancel,
        abort,
        running,
        thread,
    });
    Ok(id)
}

pub fn stop(state: &AppState) -> Result<(), String> {
    signal(state, false)
}

pub fn cancel(state: &AppState) -> Result<(), String> {
    signal(state, true)
}

pub fn release_hold(state: &AppState) -> Result<(), String> {
    let mut held = state
        .held_session
        .lock()
        .map_err(|_| "Held session lock failed")?;
    // Session lock serializes this comparison with UI/IPC replacement starts.
    let slot = state.session.lock().map_err(|_| "Session lock failed")?;
    if held.released(state.next_session.load(Ordering::Acquire))
        && let Some(handle) = slot.as_ref()
    {
        handle.stop.store(true, Ordering::Release);
    }
    Ok(())
}

fn signal(state: &AppState, cancel: bool) -> Result<(), String> {
    let slot = state.session.lock().map_err(|_| "Session lock failed")?;
    if let Some(handle) = slot.as_ref() {
        if cancel {
            handle.cancel.store(true, Ordering::Release);
            handle.abort.cancel();
        }
        handle.stop.store(true, Ordering::Release);
        Ok(())
    } else if cancel {
        Ok(())
    } else {
        Err("dictation is not running".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn active(state: &AppState, id: u64) -> (Arc<AtomicBool>, Arc<AtomicBool>) {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        state.next_session.store(id, Ordering::Release);
        *state.session.lock().unwrap() = Some(SessionHandle {
            stop: stop.clone(),
            cancel: cancel.clone(),
            abort: crate::engine::CancelToken::new(),
            running: Arc::new(AtomicBool::new(true)),
            thread: std::thread::spawn(|| {}),
        });
        (stop, cancel)
    }
    #[test]
    fn stop_drains_and_cancel_aborts_but_neither_restarts_a_session() {
        let state = AppState::default();
        assert!(stop(&state).is_err());
        assert!(cancel(&state).is_ok());
        let (stopped, cancelled) = active(&state, 1);
        stop(&state).unwrap();
        assert!(stopped.load(Ordering::Acquire));
        assert!(!cancelled.load(Ordering::Acquire));
        cancel(&state).unwrap();
        assert!(cancelled.load(Ordering::Acquire));
        assert!(
            state
                .session
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .abort
                .is_cancelled()
        );
    }
    #[test]
    fn release_is_scoped_to_the_held_session() {
        let state = AppState::default();
        let (stop, _) = active(&state, 2);
        state.held_session.lock().unwrap().started(1);
        release_hold(&state).unwrap();
        assert!(!stop.load(Ordering::Acquire));
        state.held_session.lock().unwrap().started(2);
        release_hold(&state).unwrap();
        assert!(stop.load(Ordering::Acquire));
    }
}
