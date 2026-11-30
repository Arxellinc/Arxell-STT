//! Versioned, non-executable metadata for the one validated STT family.
//! Verification is offline and uncached. A manifest cannot authorize new model
//! bytes, change scheduling, execute hooks or add a backend to the build.
use crate::engine::{DEFAULT_MODEL_ID, DEFAULT_MODEL_SHA256, DEFAULT_MODEL_SIZE};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::Read,
    path::{Path, PathBuf},
};

pub const MANIFEST_NAME: &str = "manifest.json";
pub const SCHEMA_VERSION: u32 = 1;
pub const PIPELINE: &str = "transcribe-cpp/parakeet-buffered";
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioContract {
    pub sample_rate_hz: u32,
    pub channels: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelCapabilities {
    pub batch: bool,
    pub streaming: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub role: String,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub pipeline: String,
    pub audio: AudioContract,
    pub languages: Vec<String>,
    pub capabilities: ModelCapabilities,
    pub files: Vec<Artifact>,
}

impl Manifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err("unsupported bundle schema version".into());
        }
        if self.id != DEFAULT_MODEL_ID || self.pipeline != PIPELINE {
            return Err("unsupported model identity/pipeline; this build validates only curated Parakeet GGUF".into());
        }
        if self.audio.sample_rate_hz != 16000
            || self.audio.channels != 1
            || self.languages != ["en"]
            || !self.capabilities.batch
            || !self.capabilities.streaming
        {
            return Err("bundle capabilities do not match the validated English mono 16 kHz batch/streaming model".into());
        }
        if self.files.len() != 1 || self.files[0].role != "model" {
            return Err(
                "this pipeline requires exactly one model artifact and no extra roles".into(),
            );
        }
        let model = &self.files[0];
        validate_relative_path(&model.path)?;
        if model.bytes != DEFAULT_MODEL_SIZE
            || !model.sha256.eq_ignore_ascii_case(DEFAULT_MODEL_SHA256)
        {
            return Err("bundle cannot override the curated model size/SHA-256 approval".into());
        }
        Ok(())
    }
}

/// Successful verification is a report, not a permanent authorization/cache.
/// Loading goes through Engine::load_bundle and verifies again for that load.
#[derive(Debug)]
pub struct VerifiedBundle {
    manifest: Manifest,
    #[cfg(feature = "transcribe")]
    model_path: PathBuf,
}
impl VerifiedBundle {
    pub fn open(root: &Path) -> Result<Self, String> {
        // Strip trailing separators/`.` before lstat, which can otherwise
        // dereference a final directory symlink such as `alias/` on Unix.
        let root: PathBuf = root.components().collect();
        let root_metadata =
            fs::symlink_metadata(&root).map_err(|_| "bundle directory unavailable")?;
        check_metadata(&root_metadata, true)?;
        let root = fs::canonicalize(&root).map_err(|_| "bundle directory could not be resolved")?;
        let manifest_path = contained_path(&root, MANIFEST_NAME)?;
        let mut file = File::open(manifest_path).map_err(|_| "bundle manifest unavailable")?;
        let metadata = file
            .metadata()
            .map_err(|_| "manifest metadata unavailable")?;
        check_metadata(&metadata, false)?;
        if metadata.len() > MAX_MANIFEST_BYTES {
            return Err("bundle manifest exceeds 64 KiB".into());
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "manifest read failed")?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err("bundle manifest exceeds 64 KiB".into());
        }
        let manifest: Manifest = serde_json::from_slice(&bytes)
            .map_err(|_| "invalid/ambiguous bundle manifest or unknown fields")?;
        manifest.validate()?; // Reject unsupported metadata before reading weights.
        let model_path = contained_path(&root, &manifest.files[0].path)?;
        verify_artifact(&model_path, &manifest.files[0])?;
        Ok(Self {
            manifest,
            #[cfg(feature = "transcribe")]
            model_path,
        })
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    #[cfg(feature = "transcribe")]
    pub(crate) fn model_path(&self) -> &Path {
        &self.model_path
    }
}

fn validate_relative_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.len() > 512
        || path.contains(['\\', ':'])
        || path
            .chars()
            .any(|c| c.is_control() || "<>\"|?*".contains(c))
    {
        return Err("bundle artifact path must be portable, relative and at most 512 bytes".into());
    }
    for part in path.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.len() > 128
            || part.trim() != part
            || part.ends_with([' ', '.'])
        {
            return Err("bundle paths cannot be absolute, traversing, empty or ambiguous".into());
        }
        let stem = part
            .split('.')
            .next()
            .unwrap()
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
        ) || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(
                stem.get(3..).unwrap_or(""),
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            ))
        {
            return Err("bundle paths cannot use Windows device names".into());
        }
    }
    Ok(())
}

fn check_metadata(metadata: &Metadata, directory: bool) -> Result<(), String> {
    if metadata.file_type().is_symlink() {
        return Err("bundle symlinks are refused".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("bundle reparse points/junctions are refused".into());
        }
    }
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err("bundle paths must refer to regular files/directories".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err("bundle members must not be group/world writable".into());
        }
    }
    Ok(())
}

fn contained_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    validate_relative_path(relative)?;
    let parts: Vec<_> = relative.split('/').collect();
    let mut path = root.to_owned();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let metadata = fs::symlink_metadata(&path).map_err(|_| "bundle member unavailable")?;
        check_metadata(&metadata, index + 1 < parts.len())?;
    }
    let resolved = fs::canonicalize(path).map_err(|_| "bundle member could not be resolved")?;
    if !resolved.starts_with(root) {
        return Err("bundle member escapes its root".into());
    }
    Ok(resolved)
}

fn verify_artifact(path: &Path, artifact: &Artifact) -> Result<(), String> {
    let mut file = File::open(path).map_err(|_| "bundle artifact unavailable")?;
    let before = file
        .metadata()
        .map_err(|_| "bundle artifact metadata unavailable")?;
    check_metadata(&before, false)?;
    if before.len() != artifact.bytes {
        return Err("bundle artifact size mismatch".into());
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut count = 0u64;
    let mut bounded = (&mut file).take(artifact.bytes.saturating_add(1));
    loop {
        let size = bounded
            .read(&mut buffer)
            .map_err(|_| "bundle artifact read failed")?;
        if size == 0 {
            break;
        }
        count += size as u64;
        if count > artifact.bytes {
            return Err("bundle artifact changed size while verifying".into());
        }
        hasher.update(&buffer[..size]);
    }
    let after = file
        .metadata()
        .map_err(|_| "bundle artifact metadata unavailable")?;
    check_metadata(&after, false)?;
    if count != artifact.bytes
        || after.len() != before.len()
        || after.modified().ok() != before.modified().ok()
    {
        return Err("bundle artifact changed while verifying".into());
    }
    if !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(&artifact.sha256) {
        return Err("bundle artifact SHA-256 mismatch".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
