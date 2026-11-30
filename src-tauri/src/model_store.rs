//! One pinned model; partial downloads never replace a verified installation.

use crate::engine::{DEFAULT_MODEL_SHA256, DEFAULT_MODEL_SIZE, verify_model};
use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

pub const MODEL_NAME: &str = "Parakeet Unified · English · Q4_K_M";
pub const FILE_NAME: &str = "parakeet-unified-en-0.6b-Q4_K_M.gguf";
const URL: &str = "https://huggingface.co/handy-computer/parakeet-unified-en-0.6b-gguf/resolve/843b1b175ace04f5a89d379c79e2518c0d065b25/parakeet-unified-en-0.6b-Q4_K_M.gguf";

pub struct Download {
    pub cancel: Arc<AtomicBool>,
    pub thread: JoinHandle<()>,
}

#[derive(Clone, Serialize)]
pub struct DownloadEvent {
    pub revision: u64,
    pub received: u64,
    pub total: u64,
    pub state: String,
    pub message: String,
    pub selected: bool,
    pub uses_default: bool,
}

impl Default for DownloadEvent {
    fn default() -> Self {
        Self {
            revision: 0,
            received: 0,
            total: DEFAULT_MODEL_SIZE,
            state: "idle".into(),
            message: String::new(),
            selected: false,
            uses_default: false,
        }
    }
}

// Store before emitting. A WebView can subscribe and then fetch this snapshot
// without depending on having seen startup's first (or final) download event.
fn publish(app: &AppHandle, received: u64, phase: &str, message: String, selected: bool) {
    let state = app.state::<crate::app::AppState>();
    let uses_default = state
        .settings
        .lock()
        .ok()
        .is_some_and(|s| default_path(app).is_ok_and(|p| should_auto_fetch(&s.model_path, &p)));
    let mut status = state
        .download_status
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    status.uses_default = uses_default;
    status.revision += 1;
    status.received = received;
    status.state = phase.into();
    status.message = message;
    status.selected = selected;
    let _ = app.emit("model-download", status.clone());
}

pub fn status(app: &AppHandle) -> Result<DownloadEvent, String> {
    let state = app.state::<crate::app::AppState>();
    let mut snapshot = state
        .download_status
        .lock()
        .map_err(|_| "Download status lock failed")?
        .clone();
    let settings = state.settings.lock().map_err(|_| "Settings lock failed")?;
    snapshot.uses_default = should_auto_fetch(&settings.model_path, &default_path(app)?);
    Ok(snapshot)
}

fn select_download(app: &AppHandle, path: &Path) -> Result<bool, String> {
    let state = app.state::<crate::app::AppState>();
    let mut settings = state.settings.lock().map_err(|_| "Settings lock failed")?;
    select_download_settings(&mut settings, path, &crate::ui::settings_path(app)?)
}

fn select_download_settings(
    settings: &mut crate::settings::Settings,
    path: &Path,
    settings_path: &Path,
) -> Result<bool, String> {
    // Recheck at completion: the user may have selected a custom path while
    // the transfer was running. Downloading must not override that choice.
    if !should_auto_fetch(&settings.model_path, path) {
        return Ok(false);
    }
    let mut next = settings.clone();
    next.model_path = path.to_string_lossy().into_owned();
    next.save(settings_path)?;
    *settings = next;
    Ok(true)
}

pub fn default_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("models")
        .join(FILE_NAME))
}

pub fn verified(path: &Path) -> Result<(), String> {
    verify_model(path, DEFAULT_MODEL_SHA256, Some(DEFAULT_MODEL_SIZE))
}

pub fn download(app: AppHandle, cancel: Arc<AtomicBool>) {
    let progress = |received, phase: &str, message: String| {
        publish(&app, received, phase, message, false);
    };
    let transfer = async {
        let destination = default_path(&app)?;
        if verified(&destination).is_ok() {
            return Ok(destination);
        }
        std::fs::create_dir_all(destination.parent().ok_or("model directory missing")?)
            .map_err(|e| e.to_string())?;
        let partial = destination.with_extension("gguf.part");
        let mut offset = std::fs::metadata(&partial).map_or(0, |m| m.len());
        if offset > DEFAULT_MODEL_SIZE {
            File::create(&partial).map_err(|e| e.to_string())?;
            offset = 0;
        }
        if offset < DEFAULT_MODEL_SIZE {
            // Immediate feedback for UI (and webview reloads): the first chunk
            // event otherwise arrives up to 250 ms later.
            progress(offset, "downloading", String::new());
            let client = reqwest::Client::builder()
                .https_only(true)
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(15))
                .timeout(Duration::from_secs(1800))
                .build()
                .map_err(|e| e.to_string())?;
            let mut request = client.get(URL);
            if offset > 0 {
                request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
            }
            let mut response = request
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| e.to_string())?;
            if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
                let expected = format!("bytes {offset}-");
                if !response
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|s| s.starts_with(&expected))
                {
                    return Err("Model server returned an invalid resume range.".into());
                }
            } else {
                offset = 0;
            }
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .append(offset > 0)
                .truncate(offset == 0)
                .open(&partial)
                .map_err(|e| e.to_string())?;
            let mut last_progress = std::time::Instant::now();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Download cancelled. Partial data kept for resume.".into());
                }
                let Some(bytes) = response.chunk().await.map_err(|e| e.to_string())? else {
                    break;
                };
                offset += bytes.len() as u64;
                if offset > DEFAULT_MODEL_SIZE {
                    return Err("Model download exceeded its expected size.".into());
                }
                file.write_all(&bytes).map_err(|e| e.to_string())?;
                if last_progress.elapsed() >= Duration::from_millis(250) {
                    progress(offset, "downloading", String::new());
                    last_progress = std::time::Instant::now();
                }
            }
            file.sync_all().map_err(|e| e.to_string())?;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("Download cancelled.".into());
        }
        progress(offset, "verifying", String::new());
        if let Err(error) = verified(&partial) {
            // An invalid complete partial cannot be resumed meaningfully.
            std::fs::rename(&partial, partial.with_extension("invalid"))
                .map_err(|e| e.to_string())?;
            return Err(error);
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Download cancelled. Verified partial data kept for resume.".into());
        }
        std::fs::rename(&partial, &destination).map_err(|e| e.to_string())?;
        Ok::<_, String>(destination)
    };
    let result = tauri::async_runtime::block_on(async {
        tokio::select! {
            result = transfer => result,
            _ = async { while !cancel.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(100)).await; } } => Err("Download cancelled. Partial data kept for resume.".into()),
        }
    });
    match result {
        Ok(path) => match select_download(&app, &path) {
            Ok(selected) => {
                // Loading and selection belong to the host, not a possibly
                // absent/reloading frontend's download-complete listener.
                publish(
                    &app,
                    DEFAULT_MODEL_SIZE,
                    "complete",
                    path.to_string_lossy().into_owned(),
                    selected,
                );
                if selected {
                    crate::live::preload(&app);
                }
            }
            Err(error) => progress(
                DEFAULT_MODEL_SIZE,
                "error",
                format!(
                    "Model verified, but settings could not be saved: {error}. Retry to finish setup."
                ),
            ),
        },
        Err(message) => progress(
            0,
            if cancel.load(Ordering::Relaxed) {
                "cancelled"
            } else {
                "error"
            },
            message,
        ),
    }
}

/// Start the curated-model download exactly once, whether the trigger was
/// the first-run auto-fetch or the Settings button. Reuses the shared
/// per-process guard so two triggers cannot spawn two writers.
pub fn start(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<crate::app::AppState>();
    let mut slot = state
        .download
        .lock()
        .map_err(|_| "download lock poisoned")?;
    if slot.as_ref().is_some_and(|d| !d.thread.is_finished()) {
        return Err("model download already running".into());
    }
    publish(app, 0, "starting", String::new(), false);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let handle = app.clone();
    let thread = std::thread::Builder::new()
        .name("model-download".into())
        .spawn(move || download(handle, worker_cancel))
        .map_err(|e| {
            publish(app, 0, "error", e.to_string(), false);
            e.to_string()
        })?;
    *slot = Some(Download { cancel, thread });
    Ok(())
}

pub fn cancel(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<crate::app::AppState>();
    let slot = state.download.lock().map_err(|_| "Download lock failed")?;
    if let Some(download) = slot.as_ref().filter(|d| !d.thread.is_finished()) {
        let mut status = state
            .download_status
            .lock()
            .map_err(|_| "Download status lock failed")?;
        if !["starting", "downloading", "verifying"].contains(&status.state.as_str()) {
            return Ok(());
        }
        // Serialize with completion: a late cancel must not leave a completed
        // transfer permanently labelled "cancelling".
        download.cancel.store(true, Ordering::Release);
        status.revision += 1;
        status.state = "cancelling".into();
        status.message = "Cancelling download…".into();
        let _ = app.emit("model-download", status.clone());
    }
    Ok(())
}

/// Auto-fetch applies only while no custom model location was chosen: the
/// configured path must be empty (nothing selected yet) or the curated
/// default itself. Any other value is a user decision we never override.
fn should_auto_fetch(configured: &str, default: &Path) -> bool {
    let trimmed = configured.trim();
    trimmed.is_empty() || Path::new(trimmed) == default
}

/// First-run convenience: when the configured model is the curated default
/// (or unset) and no verified copy exists yet, fetch it automatically so the
/// app becomes usable without visiting Settings. Errors surface through the
/// normal download events; they never block startup.
pub fn auto_fetch(app: &AppHandle) -> Result<bool, String> {
    let default = default_path(app)?;
    let configured = {
        let state = app.state::<crate::app::AppState>();
        state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned")?
            .model_path
            .clone()
    };
    if !should_auto_fetch(&configured, &default) {
        return Ok(false);
    }
    if verified(&default).is_ok() {
        return Ok(false);
    }
    start(app)?;
    crate::app::trace(format_args!(
        "model auto-fetch started: curated model missing at {}",
        default.display()
    ));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{select_download_settings, should_auto_fetch};
    use std::path::Path;

    fn test_directory() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "arxell-model-selection-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn completion_persists_default_selection_without_a_frontend() {
        let directory = test_directory();
        let model = directory.join("model.gguf");
        let config = directory.join("settings.json");
        let mut settings = crate::settings::Settings {
            model_path: String::new(),
            ..Default::default()
        };
        assert!(select_download_settings(&mut settings, &model, &config).unwrap());
        assert_eq!(
            crate::settings::Settings::load(&config).unwrap().model_path,
            model.to_string_lossy()
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn completion_does_not_replace_a_custom_selection_made_during_download() {
        let directory = test_directory();
        let config = directory.join("settings.json");
        let mut settings = crate::settings::Settings {
            model_path: "custom.gguf".into(),
            ..Default::default()
        };
        assert!(
            !select_download_settings(&mut settings, &directory.join("model.gguf"), &config)
                .unwrap()
        );
        assert_eq!(settings.model_path, "custom.gguf");
        assert!(!config.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_completion_save_keeps_effective_selection_unchanged() {
        let directory = test_directory();
        let blocked = directory.join("not-a-directory");
        std::fs::write(&blocked, b"unchanged").unwrap();
        let mut settings = crate::settings::Settings {
            model_path: String::new(),
            ..Default::default()
        };
        assert!(
            select_download_settings(
                &mut settings,
                &directory.join("model.gguf"),
                &blocked.join("settings.json")
            )
            .is_err()
        );
        assert!(settings.model_path.is_empty());
        assert_eq!(std::fs::read(&blocked).unwrap(), b"unchanged");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn auto_fetch_targets_only_the_default_location() {
        let default = Path::new("/app-data/models/parakeet-unified-en-0.6b-Q4_K_M.gguf");
        assert!(
            should_auto_fetch("", default),
            "unset model must auto-fetch"
        );
        assert!(should_auto_fetch("   ", default), "blank is unset");
        assert!(
            should_auto_fetch(default.to_str().unwrap(), default),
            "the curated default path itself must auto-fetch"
        );
    }

    #[test]
    fn auto_fetch_never_overrides_a_custom_model_choice() {
        let default = Path::new("/app-data/models/parakeet-unified-en-0.6b-Q4_K_M.gguf");
        assert!(!should_auto_fetch("/mnt/big/model.gguf", default));
        assert!(!should_auto_fetch(
            "/app-data/models/some-other-model.gguf",
            default
        ));
    }
}
