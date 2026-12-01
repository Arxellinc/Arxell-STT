use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::app::{APP_NAME, AppState, VERSION};
use crate::engine;

#[derive(Serialize)]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub build_id: &'static str,
    pub instance_id: &'static str,
    pub status: &'static str,
    pub warning: Option<String>,
    pub desktop_available: bool,
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        name: APP_NAME,
        version: VERSION,
        build_id: crate::app::BUILD_ID,
        instance_id: crate::app::instance_id(),
        status: if state
            .settings
            .lock()
            .is_ok_and(|settings| crate::setup::snapshot(&state, &settings).ready)
        {
            "Ready"
        } else {
            "Setup required"
        },
        warning: state.setup_error.lock().ok().and_then(|s| s.clone()),
        desktop_available: cfg!(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "macos"
        )),
    }
}

#[tauri::command]
pub fn begin_shortcut_capture(state: State<'_, AppState>) -> Result<(), String> {
    crate::shortcuts::begin_capture(&state)
}

#[tauri::command]
pub fn end_shortcut_capture(state: State<'_, AppState>) {
    crate::shortcuts::end_capture(&state);
}

#[tauri::command]
pub fn reauthorize_shortcut(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let shortcut = state
        .settings
        .lock()
        .map_err(|_| "Settings lock failed")?
        .shortcut
        .clone();
    crate::shortcuts::reauthorize(&app, &shortcut)
}

#[tauri::command]
pub fn desktop_status() -> crate::platform::DesktopStatus {
    crate::platform::status()
}

#[tauri::command]
pub fn setup_status(state: State<'_, AppState>) -> Result<crate::setup::Snapshot, String> {
    let settings = state.settings.lock().map_err(|_| "Settings lock failed")?;
    Ok(crate::setup::snapshot(&state, &settings))
}

struct SetupGuard(AppHandle);
impl Drop for SetupGuard {
    fn drop(&mut self) {
        self.0
            .state::<AppState>()
            .setup_busy
            .store(false, Ordering::Release);
        crate::app::trace(format_args!("setup request ended"));
    }
}

fn begin_permission_check(app: &AppHandle) -> Result<SetupGuard, String> {
    let state = app.state::<AppState>();
    let session = state.session.lock().map_err(|_| "Session lock failed")?;
    if state.shortcut_capture.load(Ordering::Acquire) {
        return Err("Finish recording the shortcut before permission setup.".into());
    }
    if session
        .as_ref()
        .is_some_and(|session| session.running.load(Ordering::Acquire))
    {
        return Err("Stop dictation before checking permissions.".into());
    }
    state
        .setup_busy
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| "A permission check is already running. Complete the system dialog before retrying.")?;
    Ok(SetupGuard(app.clone()))
}

#[tauri::command]
pub async fn setup_permissions(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<crate::setup::Snapshot, String> {
    crate::app::trace(format_args!("setup command received"));
    let guard = begin_permission_check(&app)?;
    crate::app::trace(format_args!("setup started"));
    let settings = app
        .state::<AppState>()
        .settings
        .lock()
        .map_err(|_| "Settings lock failed")?
        .clone();
    let worker_app = app.clone();
    let microphone_settings = settings.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::setup::check_microphone(&worker_app.state::<AppState>(), &microphone_settings)
    })
    .await
    .map_err(|e| e.to_string())??;
    crate::app::trace(format_args!("setup microphone=verified"));
    // Optional desktop/shortcut grants are deliberate Settings actions. Their
    // denial must not turn a successful microphone check into a core failure.
    let _ = window;
    drop(guard);
    crate::app::trace(format_args!("setup finished"));
    let state = app.state::<AppState>();
    Ok(crate::setup::snapshot(&state, &settings))
}

async fn verify_desktop(app: &AppHandle, window: tauri::WebviewWindow) -> Result<(), String> {
    let result = prepare_system_input(window).await;
    crate::app::trace(format_args!("setup desktop_success={}", result.is_ok()));
    let state = app.state::<AppState>();
    let mut checks = state
        .setup_checks
        .lock()
        .map_err(|_| "Setup state lock failed")?;
    checks.desktop_verified = result.is_ok() && crate::platform::status().keyboard_ready;
    checks.desktop_error = result.as_ref().err().cloned();
    result
}

async fn prepare_system_input(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let parent = if crate::platform::status().permission_required {
        Some(crate::platform::portal_parent::Parent::export(window).await?)
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let _ = window;
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        let id = parent.as_ref().map(|p| p.id.as_str()).unwrap_or("");
        #[cfg(not(target_os = "linux"))]
        let id = "";
        crate::platform::prepare_with_parent(id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn prepare_desktop(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<crate::platform::DesktopStatus, String> {
    let _guard = begin_permission_check(&app)?;
    let enabled = app
        .state::<AppState>()
        .settings
        .lock()
        .map_err(|_| "Settings lock failed")?
        .advanced
        .desktop_enabled;
    if !enabled {
        return Err(
            "Enable streaming into other applications before granting keyboard access.".into(),
        );
    }
    verify_desktop(&app, window).await?;
    Ok(crate::platform::status())
}

#[tauri::command]
pub fn engine_probe() -> Result<engine::ProbeStatus, String> {
    engine::probe_status()
}

#[tauri::command]
pub fn start_dictation(app: AppHandle, state: State<'_, AppState>) -> Result<u64, String> {
    start_dictation_from(app, state, true)
}

pub(crate) fn start_dictation_from(
    app: AppHandle,
    state: State<'_, AppState>,
    wait_for_focus: bool,
) -> Result<u64, String> {
    start_with_options(
        app,
        state,
        crate::live::SessionOptions {
            wait_for_focus,
            hold_to_speak: false,
        },
    )
}

pub(crate) fn start_with_options(
    app: AppHandle,
    state: State<'_, AppState>,
    options: crate::live::SessionOptions,
) -> Result<u64, String> {
    crate::session::start(app, &state, options)
}

#[tauri::command]
pub fn cancel_dictation(state: State<'_, AppState>) -> Result<(), String> {
    crate::session::cancel(&state)
}

pub fn settings_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("settings.json"))
}

#[tauri::command]
pub fn get_settings(
    _app: AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::settings::Settings, String> {
    let settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned")?;
    Ok(settings.clone())
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: crate::settings::Settings,
) -> Result<(), String> {
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    if state.setup_busy.load(Ordering::Acquire) {
        return Err("Finish the permission check before changing settings.".into());
    }
    if session
        .as_ref()
        .is_some_and(|s| s.running.load(Ordering::Acquire))
    {
        return Err("stop dictation before changing settings".into());
    }
    let mut current = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned")?;
    settings.validate()?;
    crate::shortcuts::validate(&settings.shortcut)?;
    let old = current.clone();
    let api_changed = (
        old.advanced.api_enabled,
        old.advanced.api_port,
        &old.advanced.api_token,
        old.advanced.api_max_seconds,
    ) != (
        settings.advanced.api_enabled,
        settings.advanced.api_port,
        &settings.advanced.api_token,
        settings.advanced.api_max_seconds,
    ) || old.model_path != settings.model_path
        || old.advanced.backend != settings.advanced.backend
        || old.advanced.stream_preset != settings.advanced.stream_preset;
    let mut api = state.api.lock().map_err(|_| "API lock poisoned")?;
    let path = settings_path(&app)?;
    if state
        .setup_error
        .lock()
        .map_err(|_| "setup lock poisoned")?
        .is_some()
        && path.exists()
    {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        std::fs::copy(&path, path.with_extension(format!("invalid-{stamp}.json")))
            .map_err(|e| e.to_string())?;
    }
    let mut shortcut_applied = false;
    let result = (|| {
        if settings.advanced.desktop_enabled && !old.advanced.desktop_enabled {
            // Register before the user returns to the destination window.
            crate::platform::initialize_desktop()?;
        }
        crate::shortcuts::apply(&app, &old.shortcut, &settings.shortcut)?;
        shortcut_applied = true;
        if api_changed {
            configure_api(&app, &mut api, &settings)?;
        }
        settings.save(&path)
    })();
    if let Err(mut error) = result {
        if shortcut_applied
            && let Err(rollback) = crate::shortcuts::apply(&app, &settings.shortcut, &old.shortcut)
        {
            error.push_str(&format!("; shortcut recovery failed: {rollback}"));
        }
        if api_changed && let Err(rollback) = configure_api(&app, &mut api, &old) {
            error.push_str(&format!("; API recovery failed: {rollback}"));
        }
        return Err(error);
    }
    if old.model_path != settings.model_path || old.advanced.backend != settings.advanced.backend {
        if let Ok(mut cache) = state.engine.try_lock() {
            cache.engine = None;
        }
        // Even when an API call still owns the cache, Ready must not describe
        // the old model/backend after settings have changed.
        crate::app::set_model_status(&app, crate::app::ModelStatus::Missing, None);
    }
    let x11_keyboard = settings.advanced.x11_keyboard_enabled;
    let theme = settings.theme;
    *current = settings;
    crate::platform::set_x11_keyboard(x11_keyboard);
    apply_window_theme(&app, theme);
    *state
        .setup_error
        .lock()
        .map_err(|_| "setup lock poisoned")? = None;
    Ok(())
}

pub fn apply_window_theme(app: &AppHandle, theme: crate::settings::ThemeMode) {
    if let Some(window) = app.get_webview_window("main") {
        let native = match theme {
            crate::settings::ThemeMode::Auto => None,
            crate::settings::ThemeMode::Dark => Some(tauri::Theme::Dark),
            crate::settings::ThemeMode::Light => Some(tauri::Theme::Light),
        };
        let _ = window.set_theme(native);
    }
}

fn configure_api(
    app: &AppHandle,
    slot: &mut Option<crate::host_api::ApiServer>,
    settings: &crate::settings::Settings,
) -> Result<(), String> {
    if let Some(server) = slot.take() {
        server.shutdown();
    }
    if settings.advanced.api_enabled {
        *slot = Some(crate::host_api::ApiServer::start(
            app.clone(),
            settings.clone(),
        )?);
    }
    Ok(())
}

/// Saves the transcript as UTF-8 text in the user's Documents folder.
#[tauri::command]
pub fn save_transcript(app: AppHandle, text: String, filename: String) -> Result<String, String> {
    if text.trim().is_empty() || text.len() > 4 * 1024 * 1024 {
        return Err("transcript is empty or too large".into());
    }
    if !filename.ends_with(".txt")
        || !filename
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("invalid transcript file name".into());
    }
    let directory = app
        .path()
        .document_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let path = directory.join(filename);
    create_export(&path, &text)?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn set_always_on_top(app: AppHandle, pinned: bool) -> Result<bool, String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "Main window unavailable.".to_string())?;
    window
        .set_always_on_top(pinned)
        .map_err(|e| e.to_string())?;
    Ok(pinned)
}

#[tauri::command]
pub fn set_window_size(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    if !width.is_finite() || !height.is_finite() {
        return Err("Invalid window dimensions.".into());
    }
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "Main window unavailable.".to_string())?;
    let size = tauri::LogicalSize::new(width.clamp(340.0, 1600.0), height.clamp(120.0, 1200.0));
    window.set_size(size).map_err(|e| e.to_string())
}

fn with_transcripts<T>(
    state: &State<'_, AppState>,
    work: impl FnOnce(&crate::store::Store) -> Result<T, String>,
) -> Result<T, String> {
    let store = state
        .transcripts
        .lock()
        .map_err(|_| "Transcript storage lock failed.".to_string())?;
    work(
        store.as_ref().ok_or_else(|| {
            "Transcript storage is unavailable. Restart Arxell Speak.".to_string()
        })?,
    )
}

/// Reads the current draft plus the newest `count` history entries.
#[tauri::command]
pub fn transcript_load(
    state: State<'_, AppState>,
    count: u32,
) -> Result<crate::store::Page, String> {
    with_transcripts(&state, |store| store.load(count as usize))
}

/// Durable checkpoint for the live draft. Returns only after the record is
/// flushed, so the WebView can keep a failed checkpoint at the head of its
/// recovery queue.
#[tauri::command]
pub fn transcript_save_draft(
    state: State<'_, AppState>,
    entry: crate::store::DraftEntry,
) -> Result<(), String> {
    with_transcripts(&state, |store| store.save_draft(entry))
}

/// Archives the previous transcript and installs the next draft in one record.
#[tauri::command]
pub fn transcript_replace_draft(
    state: State<'_, AppState>,
    previous: Option<crate::store::DraftEntry>,
    next: crate::store::DraftEntry,
    limit: u32,
) -> Result<(), String> {
    with_transcripts(&state, |store| store.replace_draft(previous, next, limit))
}

#[tauri::command]
pub fn transcript_trim_history(state: State<'_, AppState>, limit: u32) -> Result<(), String> {
    with_transcripts(&state, |store| store.trim_history(limit))
}

#[tauri::command]
pub fn transcript_clear_history(state: State<'_, AppState>) -> Result<(), String> {
    with_transcripts(&state, |store| store.clear_history())
}

#[tauri::command]
pub fn transcript_delete_entry(state: State<'_, AppState>, id: u64) -> Result<(), String> {
    with_transcripts(&state, |store| store.delete_entry(id))
}

/// One-time import of the previous WebView IndexedDB store. Refuses to merge
/// into a host store that already contains a draft or history.
#[tauri::command]
pub fn transcript_import(
    state: State<'_, AppState>,
    draft: Option<crate::store::DraftEntry>,
    history: Vec<crate::store::HistoryEntry>,
) -> Result<(), String> {
    with_transcripts(&state, |store| store.import(draft, history))
}

fn create_export(path: &std::path::Path, text: &str) -> Result<(), String> {
    // Never silently replace an earlier export, even on same-second filenames.
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|e| format!("Could not create export (existing files are kept): {e}"))?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("Export could not be completed; partial file may remain: {e}"))
}

#[derive(serde::Serialize)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub installed: bool,
}

fn resolved_model_path(
    app: &AppHandle,
    spec: &crate::model_store::ModelSpec,
    configured_path: &str,
) -> Result<std::path::PathBuf, String> {
    let configured = std::path::Path::new(configured_path.trim());
    if !configured_path.trim().is_empty()
        && configured.file_name().and_then(|n| n.to_str()) == Some(spec.file_name)
        && std::fs::metadata(configured).is_ok_and(|m| m.len() == spec.size)
    {
        return Ok(configured.to_path_buf());
    }
    if let Some(env_path) = std::env::var_os("ARXELL_MODEL") {
        let env_path = std::path::PathBuf::from(env_path);
        if env_path.file_name().and_then(|n| n.to_str()) == Some(spec.file_name)
            && std::fs::metadata(&env_path).is_ok_and(|m| m.len() == spec.size)
        {
            return Ok(env_path);
        }
    }
    crate::model_store::path_for(app, spec)
}

/// Curated models offered in the header dropdown and Settings.
#[tauri::command]
pub fn model_catalogue(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ModelChoice>, String> {
    let settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned")?
        .clone();
    let mut choices = Vec::with_capacity(crate::model_store::MODELS.len());
    for spec in crate::model_store::MODELS {
        let path = resolved_model_path(&app, spec, &settings.model_path)?;
        let installed = std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() == spec.size);
        choices.push(ModelChoice {
            id: spec.id.into(),
            name: spec.name.into(),
            path: path.display().to_string(),
            size: spec.size,
            installed,
        });
    }
    Ok(choices)
}

#[tauri::command]
pub fn select_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<crate::settings::Settings, String> {
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    if state.setup_busy.load(Ordering::Acquire) {
        return Err("Finish the permission check before switching models.".into());
    }
    if session
        .as_ref()
        .is_some_and(|s| s.running.load(Ordering::Acquire))
    {
        return Err("Stop dictation before switching models.".into());
    }
    drop(session);
    if state
        .download
        .lock()
        .map_err(|_| "download lock poisoned")?
        .as_ref()
        .is_some_and(|d| !d.thread.is_finished())
    {
        return Err("Wait for or cancel the current model download before switching.".into());
    }
    let spec = crate::model_store::find_by_id(&model_id)
        .ok_or_else(|| format!("Unknown speech model: {model_id}"))?;
    let mut current = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned")?;
    let target_path = resolved_model_path(&app, spec, &current.model_path)?;
    let target_str = target_path.to_string_lossy().into_owned();
    let installed =
        std::fs::metadata(&target_path).is_ok_and(|metadata| metadata.len() == spec.size);
    let mut next = current.clone();
    next.model_path = target_str;
    next.validate()?;
    let path = settings_path(&app)?;
    next.save(&path)?;
    let api_restart = current.model_path != next.model_path && next.advanced.api_enabled;
    *current = next.clone();
    drop(current);
    if api_restart {
        let mut api = state.api.lock().map_err(|_| "API lock poisoned")?;
        let _ = configure_api(&app, &mut api, &next);
    }
    if installed {
        crate::live::preload(&app);
    } else {
        crate::app::set_model_status(&app, crate::app::ModelStatus::Missing, None);
        crate::model_store::start_for(&app, Some(spec.id))?;
    }
    Ok(next)
}

#[tauri::command]
pub fn input_devices() -> Result<Vec<crate::mic::InputDevice>, String> {
    crate::mic::devices()
}

#[tauri::command]
pub fn model_status(state: State<'_, AppState>) -> serde_json::Value {
    let name = state.loaded_model.lock().ok().and_then(|name| name.clone());
    let model_state = state
        .model_status
        .lock()
        .map(|status| status.as_str().to_string())
        .unwrap_or_else(|_| "error".into());
    let snapshot = state.snapshot.lock().ok().map(|s| s.clone());
    serde_json::json!({"loaded_model":name,"model_state":model_state,"snapshot":snapshot})
}

#[tauri::command]
pub fn preload_model(app: AppHandle) {
    crate::live::preload(&app);
}

#[tauri::command]
pub fn new_api_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[tauri::command]
pub fn download_model(app: AppHandle, model_id: Option<String>) -> Result<(), String> {
    crate::model_store::start_for(&app, model_id.as_deref())
}

#[tauri::command]
pub fn model_download_status(app: AppHandle) -> Result<crate::model_store::DownloadEvent, String> {
    crate::model_store::status(&app)
}

#[tauri::command]
pub fn cancel_download(app: AppHandle) -> Result<(), String> {
    crate::model_store::cancel(&app)
}

#[tauri::command]
pub async fn verify_model_file(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::model_store::verified(std::path::Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn unload_model(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let mut cache = state.engine.try_lock().map_err(|_| "model is in use")?;
    cache.engine = None;
    drop(cache);
    // The one intentional path to "no model loaded".
    crate::app::set_model_status(&app, crate::app::ModelStatus::Missing, None);
    Ok(())
}

#[tauri::command]
pub fn reset_settings(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::settings::Settings, String> {
    let old = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned")?
        .clone();
    let mut settings = old.restored_defaults();
    settings.advanced.api_token = new_api_token()?;
    save_settings(app, state, settings.clone())?;
    Ok(settings)
}

#[tauri::command]
pub fn stop_dictation(state: State<'_, AppState>) -> Result<(), String> {
    crate::session::stop(&state)
}

#[cfg(test)]
mod export_tests {
    #[test]
    fn a_repeated_export_never_overwrites_an_existing_file() {
        let path =
            std::env::temp_dir().join(format!("arxell-export-{}.txt", getrandom::u64().unwrap()));
        super::create_export(&path, "original héllo").unwrap();
        assert!(super::create_export(&path, "replacement").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original héllo");
        std::fs::remove_file(path).unwrap();
    }
}
