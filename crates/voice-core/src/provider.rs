//! Explicit provider capabilities; unsupported operations are never emulated.
use crate::{
    cancel::CancelToken,
    engine::{EngineInfo, StreamHooks, StreamOutcome, StreamPreset},
};
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Capabilities {
    pub batch: bool,
    pub streaming: bool,
    pub cancellation: bool,
    pub sample_rate_hz: u32,
    pub channels: u16,
}

/// Input is mono finite f32 PCM at the advertised sample rate. Callers enforce
/// resource limits; providers must honor cancellation during native inference.
pub trait SttProvider {
    fn capabilities(&self) -> Capabilities;
    fn info(&self) -> EngineInfo;
    fn transcribe(&mut self, pcm: &[f32], cancel: &CancelToken) -> Result<String, String>;
    fn stream(
        &mut self,
        hooks: &mut dyn StreamHooks,
        preset: StreamPreset,
        cancel: &CancelToken,
    ) -> Result<StreamOutcome, String>;
}

#[cfg(feature = "transcribe")]
impl SttProvider for crate::engine::Engine {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            batch: true,
            streaming: true,
            cancellation: true,
            sample_rate_hz: 16_000,
            channels: 1,
        }
    }
    fn info(&self) -> EngineInfo {
        self.info()
    }
    fn transcribe(&mut self, pcm: &[f32], cancel: &CancelToken) -> Result<String, String> {
        self.transcribe_cancellable(pcm, cancel)
    }
    fn stream(
        &mut self,
        hooks: &mut dyn StreamHooks,
        preset: StreamPreset,
        cancel: &CancelToken,
    ) -> Result<StreamOutcome, String> {
        self.run_stream_cancellable(hooks, preset, cancel)
    }
}
