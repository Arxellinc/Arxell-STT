//! Cloneable cancellation shared by callers and optional native inference.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
    #[cfg(feature = "transcribe")]
    native: transcribe_cpp::CancelToken,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            #[cfg(feature = "transcribe")]
            native: transcribe_cpp::CancelToken::new(),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        #[cfg(feature = "transcribe")]
        self.native.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    #[cfg(feature = "transcribe")]
    pub(crate) fn native(&self) -> &transcribe_cpp::CancelToken {
        &self.native
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clones_share_cancellation() {
        let token = CancelToken::new();
        let clone = token.clone();
        clone.cancel();
        assert!(token.is_cancelled());
        assert!(!CancelToken::new().is_cancelled());
        #[cfg(feature = "transcribe")]
        assert!(token.native().is_cancelled());
    }
}
