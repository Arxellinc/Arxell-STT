//! Single-model admission with no waiting queue, bounded audio and cooperative
//! deadlines. Native providers receive cancellation even while inference runs.
//! A provider/source that ignores cancellation cannot be forcibly interrupted.
use crate::{
    cancel::CancelToken,
    engine::{StreamHooks, StreamOutcome, StreamPreset},
    provider::SttProvider,
};
use std::{
    sync::{Mutex, TryLockError, mpsc},
    time::Duration,
};

pub const MAX_SECONDS: u64 = 600;
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy)]
pub struct Limits {
    pub audio_seconds: u64,
    pub deadline: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            audio_seconds: 120,
            deadline: Duration::from_secs(180),
        }
    }
}

impl Limits {
    pub fn validate(self) -> Result<(), String> {
        if self.audio_seconds == 0
            || self.audio_seconds > MAX_SECONDS
            || self.deadline.is_zero()
            || self.deadline > Duration::from_secs(MAX_SECONDS)
        {
            return Err("limits must be positive and at most 600 seconds".into());
        }
        Ok(())
    }
}

pub struct Scheduler<P> {
    provider: Mutex<P>,
    limits: Limits,
}

impl<P: SttProvider> Scheduler<P> {
    pub fn new(provider: P, limits: Limits) -> Result<Self, String> {
        limits.validate()?;
        let caps = provider.capabilities();
        if caps.sample_rate_hz != 16_000 || caps.channels != 1 || !caps.cancellation {
            return Err("scheduler requires cancellable mono 16 kHz inference".into());
        }
        Ok(Self {
            provider: Mutex::new(provider),
            limits,
        })
    }

    fn run<T>(
        &self,
        cancel: &CancelToken,
        operation: impl FnOnce(&mut P) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut provider = match self.provider.try_lock() {
            Ok(provider) => provider,
            Err(TryLockError::WouldBlock) => return Err("model busy; request not queued".into()),
            Err(TryLockError::Poisoned(_)) => {
                return Err("model worker failed; restart required".into());
            }
        };
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let (done, receiver) = mpsc::sync_channel(1);
        let deadline = self.limits.deadline;
        let started = std::time::Instant::now();
        let result = std::thread::scope(move |scope| {
            scope.spawn(move || {
                if matches!(
                    receiver.recv_timeout(deadline),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    cancel.cancel();
                }
            });
            let result = operation(&mut provider);
            let _ = done.send(());
            result
        });
        if cancel.is_cancelled() || started.elapsed() >= deadline {
            cancel.cancel();
            Err("cancelled or deadline exceeded".into())
        } else {
            result
        }
    }

    pub fn transcribe(&self, pcm: &[f32], cancel: &CancelToken) -> Result<String, String> {
        if pcm.is_empty()
            || pcm.len() as u64 > self.limits.audio_seconds * 16_000
            || pcm.iter().any(|s| !s.is_finite() || s.abs() > 1.0)
        {
            return Err("invalid or oversized mono 16 kHz PCM".into());
        }
        self.run(cancel, |provider| {
            if !provider.capabilities().batch {
                return Err("batch transcription unsupported".into());
            }
            let text = provider.transcribe(pcm, cancel)?;
            if text.len() > MAX_TEXT_BYTES {
                return Err("transcript exceeded text limit".into());
            }
            Ok(text)
        })
    }

    pub fn stream(
        &self,
        hooks: &mut dyn StreamHooks,
        preset: StreamPreset,
        cancel: &CancelToken,
    ) -> Result<StreamOutcome, String> {
        self.run(cancel, |provider| {
            if !provider.capabilities().streaming {
                return Err("streaming unsupported".into());
            }
            let mut bounded = BoundedHooks {
                inner: hooks,
                cancel,
                remaining: self.limits.audio_seconds * 16_000,
                error: None,
            };
            let result = provider.stream(&mut bounded, preset, cancel);
            if let Some(error) = bounded.error {
                return Err(error);
            }
            let result = result?;
            if result.final_text.len() > MAX_TEXT_BYTES
                || result.final_committed.len() > MAX_TEXT_BYTES
            {
                return Err("transcript exceeded text limit".into());
            }
            Ok(result)
        })
    }
}

struct BoundedHooks<'a> {
    inner: &'a mut dyn StreamHooks,
    cancel: &'a CancelToken,
    remaining: u64,
    error: Option<String>,
}
impl StreamHooks for BoundedHooks<'_> {
    fn next_frame(&mut self) -> Option<crate::capture::AudioFrame> {
        if self.cancelled() {
            return None;
        }
        let frame = self.inner.next_frame()?;
        if frame.pcm.is_empty()
            || frame.pcm.len() as u64 > self.remaining
            || frame.pcm.iter().any(|s| !s.is_finite() || s.abs() > 1.0)
        {
            self.error = Some("invalid or oversized streaming PCM".into());
            self.cancel.cancel();
            return None;
        }
        self.remaining -= frame.pcm.len() as u64;
        Some(frame)
    }
    fn on_text(&mut self, input_ms: i64, committed: &str, tentative: &str) {
        if committed.len().saturating_add(tentative.len()) > MAX_TEXT_BYTES {
            self.error = Some("transcript exceeded text limit".into());
            self.cancel.cancel();
        } else if !self.cancelled() {
            self.inner.on_text(input_ms, committed, tentative);
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.is_cancelled() || self.inner.cancelled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::EngineInfo, provider::Capabilities};
    struct Fake;
    impl SttProvider for Fake {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                batch: true,
                streaming: false,
                cancellation: true,
                sample_rate_hz: 16000,
                channels: 1,
            }
        }
        fn info(&self) -> EngineInfo {
            EngineInfo {
                backend: "fake".into(),
                device: "test".into(),
            }
        }
        fn transcribe(&mut self, _: &[f32], _: &CancelToken) -> Result<String, String> {
            Ok("fixture".into())
        }
        fn stream(
            &mut self,
            _: &mut dyn StreamHooks,
            _: StreamPreset,
            _: &CancelToken,
        ) -> Result<StreamOutcome, String> {
            panic!("unsupported stream must not run")
        }
    }
    #[test]
    fn admission_and_input_limits() {
        let scheduler = Scheduler::new(Fake, Limits::default()).unwrap();
        let cancel = CancelToken::new();
        assert_eq!(
            scheduler.transcribe(&[0.0; 256], &cancel).unwrap(),
            "fixture"
        );
        for pcm in [
            vec![],
            vec![f32::NAN],
            vec![1.1],
            vec![0.0; 120 * 16000 + 1],
        ] {
            assert!(scheduler.transcribe(&pcm, &cancel).is_err());
        }
        let _lease = scheduler.provider.lock().unwrap();
        assert!(
            scheduler
                .transcribe(&[0.0], &cancel)
                .unwrap_err()
                .contains("not queued")
        );
    }
    #[test]
    fn cancellation_and_invalid_limits() {
        assert!(
            Scheduler::new(
                Fake,
                Limits {
                    audio_seconds: 0,
                    ..Limits::default()
                }
            )
            .is_err()
        );
        assert!(
            Scheduler::new(
                Fake,
                Limits {
                    deadline: Duration::ZERO,
                    ..Limits::default()
                }
            )
            .is_err()
        );
        let scheduler = Scheduler::new(Fake, Limits::default()).unwrap();
        let token = CancelToken::new();
        token.cancel();
        assert!(scheduler.transcribe(&[0.0], &token).is_err());
    }
    #[test]
    fn deadline_cancels_in_flight_work() {
        let scheduler = Scheduler::new(
            Fake,
            Limits {
                deadline: Duration::from_millis(5),
                ..Limits::default()
            },
        )
        .unwrap();
        let token = CancelToken::new();
        let result = scheduler.run(&token, |_| {
            while !token.is_cancelled() {
                std::thread::yield_now();
            }
            Ok(())
        });
        assert!(result.is_err());
        assert!(token.is_cancelled());
        assert!(scheduler.provider.try_lock().is_ok());
    }
    #[test]
    fn unsupported_stream_is_rejected() {
        struct Empty;
        impl StreamHooks for Empty {
            fn next_frame(&mut self) -> Option<crate::capture::AudioFrame> {
                None
            }
            fn on_text(&mut self, _: i64, _: &str, _: &str) {}
        }
        assert!(
            Scheduler::new(Fake, Limits::default())
                .unwrap()
                .stream(&mut Empty, StreamPreset::default(), &CancelToken::new())
                .unwrap_err()
                .contains("unsupported")
        );
    }

    #[test]
    fn provider_panic_poisoning_refuses_reuse() {
        let scheduler = Scheduler::new(Fake, Limits::default()).unwrap();
        let panic = std::panic::catch_unwind(|| {
            let _: Result<(), String> =
                scheduler.run(&CancelToken::new(), |_| panic!("fixture failure"));
        });
        assert!(panic.is_err());
        assert!(
            scheduler
                .transcribe(&[0.0], &CancelToken::new())
                .unwrap_err()
                .contains("restart required")
        );
    }

    #[test]
    fn streaming_wrapper_bounds_audio_text_and_cancellation() {
        use crate::capture::AudioFrame;
        struct Source {
            pcm: Vec<f32>,
            updates: usize,
            cancelled: bool,
        }
        impl StreamHooks for Source {
            fn next_frame(&mut self) -> Option<AudioFrame> {
                Some(AudioFrame {
                    pcm: self.pcm.clone(),
                    seq: 0,
                    t_start_ms: 0,
                    t_end_ms: 16,
                    speech: true,
                })
            }
            fn on_text(&mut self, _: i64, _: &str, _: &str) {
                self.updates += 1;
            }
            fn cancelled(&self) -> bool {
                self.cancelled
            }
        }
        for pcm in [vec![], vec![f32::NAN], vec![2.0], vec![0.0; 257]] {
            let mut source = Source {
                pcm,
                updates: 0,
                cancelled: false,
            };
            let cancel = CancelToken::new();
            let mut hooks = BoundedHooks {
                inner: &mut source,
                cancel: &cancel,
                remaining: 256,
                error: None,
            };
            assert!(hooks.next_frame().is_none());
            assert!(hooks.error.is_some());
            assert!(cancel.is_cancelled());
        }
        let mut source = Source {
            pcm: vec![0.0; 256],
            updates: 0,
            cancelled: false,
        };
        let cancel = CancelToken::new();
        let mut hooks = BoundedHooks {
            inner: &mut source,
            cancel: &cancel,
            remaining: 256,
            error: None,
        };
        assert!(hooks.next_frame().is_some());
        hooks.on_text(16, "fixture", "");
        hooks.on_text(16, &"x".repeat(MAX_TEXT_BYTES + 1), "");
        assert!(hooks.error.is_some());
        assert!(hooks.next_frame().is_none());
        drop(hooks);
        assert_eq!(source.updates, 1);
        source.cancelled = true;
        let token = CancelToken::new();
        let mut hooks = BoundedHooks {
            inner: &mut source,
            cancel: &token,
            remaining: 256,
            error: None,
        };
        assert!(hooks.next_frame().is_none());
    }
}
