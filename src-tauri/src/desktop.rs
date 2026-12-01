//! Interactive desktop delivery only. The local API cannot create this worker.
//!
//! Recognition publishes cumulative STABLE text into a single latest-value slot.
//! Focus discovery and slow accessibility calls never block capture/inference.
//! Ambiguous delivery is never retried, and a bound destination is never replaced.
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

#[derive(Default)]
struct Pending {
    text: String,
    finished: bool,
    submit: bool,
    backspaces: usize,
    cancel: bool,
}

pub struct DesktopStream {
    shared: Arc<(Mutex<Pending>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A short footer notice with the diagnostic reason kept separately.
#[derive(Clone, Debug, serde::Serialize)]
pub struct DeliveryFailure {
    pub message: &'static str,
    pub detail: String,
    pub stage: DeliveryStage,
    /// Accepted by the adapter; terminal transports cannot prove app readback.
    pub accepted_characters: usize,
    /// Attempted batch may be partially inserted. Never automatically replay it.
    pub uncertain_characters: usize,
    /// Recognized suffix not attempted by this worker at failure time.
    pub unattempted_characters: usize,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStage {
    Discovery,
    Validation,
    Modifiers,
    Recognition,
    Insertion,
    Internal,
}

impl DeliveryFailure {
    fn unavailable(detail: String) -> Self {
        Self {
            message: "Desktop target unavailable.",
            detail,
            stage: DeliveryStage::Discovery,
            accepted_characters: 0,
            uncertain_characters: 0,
            unattempted_characters: 0,
        }
    }

    pub(crate) fn stopped(detail: String) -> Self {
        Self {
            message: "Desktop typing stopped.",
            detail,
            stage: DeliveryStage::Internal,
            accepted_characters: 0,
            uncertain_characters: 0,
            unattempted_characters: 0,
        }
    }

    fn progress(
        mut self,
        stage: DeliveryStage,
        ledger: &AppendLedger,
        desired: &str,
        uncertain: usize,
    ) -> Self {
        self.stage = stage;
        self.accepted_characters = ledger.sent.chars().count();
        self.uncertain_characters = uncertain;
        self.unattempted_characters = desired
            .strip_prefix(&ledger.sent)
            .map_or(0, |suffix| suffix.chars().count().saturating_sub(uncertain));
        self
    }
}

/// Append-only delivery ledger, shared by all platforms. An unacknowledged
/// insertion is fatal: replaying it could duplicate text or a shell command.
#[derive(Default)]
pub(crate) struct AppendLedger {
    sent: String,
    failed: bool,
}
impl AppendLedger {
    pub fn suffix<'a>(&self, desired: &'a str) -> Result<&'a str, String> {
        if self.failed {
            return Err("Desktop typing has stopped for this session.".into());
        }
        desired
            .strip_prefix(&self.sent)
            .ok_or_else(|| "Recognition revised text already typed.".into())
    }
    pub fn acknowledge(&mut self, text: &str) {
        self.sent.push_str(text);
    }
    pub fn rewind_chars(&mut self, count: usize) -> usize {
        let sent_chars = self.sent.chars().count();
        let actual = count.min(sent_chars);
        let keep = sent_chars - actual;
        if let Some((byte_idx, _)) = self.sent.char_indices().nth(keep) {
            self.sent.truncate(byte_idx);
        } else if keep == 0 {
            self.sent.clear();
        }
        actual
    }
    pub fn fail(&mut self) {
        self.failed = true;
    }
}

/// Keyboard paths may never turn recognized text into Enter, Escape, Tab,
/// control sequences, or terminal paste delimiters. No clipboard is involved.
pub(crate) fn keyboard_text(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Acknowledges one exact insertion without assuming the caret's byte offset.
/// Used only when an accessibility provider exposes the complete field value.
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) fn is_insertion(before: &str, after: &str, inserted: &str) -> bool {
    if before.len().checked_add(inserted.len()) != Some(after.len()) {
        return false;
    }
    let prefix: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let suffix: usize = before
        .chars()
        .rev()
        .zip(after.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let start = before.len().saturating_sub(suffix);
    if start > prefix {
        return false;
    }
    before
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(before.len()))
        .filter(|i| *i >= start && *i <= prefix)
        .any(|i| after[i..].strip_prefix(inserted) == Some(&before[i..]))
}

/// An immutable observation of a Windows field. UI Automation ranges are
/// provider-owned and may move as the document changes; never keep a range as
/// the session's expected caret. The offset is a byte boundary in `text`.
#[cfg(any(target_os = "windows", test))]
#[derive(PartialEq, Eq)]
pub(crate) struct WindowsFieldSnapshot {
    pub text: String,
    pub caret: Option<usize>,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsFieldSnapshot {
    pub fn await_acknowledgement(
        &self,
        inserted: &str,
        timeout: Duration,
        mut observe: impl FnMut() -> Result<Option<Self>, String>,
    ) -> Result<Self, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(after) = observe()?
                && self.acknowledges(&after, inserted)
            {
                return Ok(after);
            }
            if Instant::now() >= deadline {
                return Err("Windows did not confirm the typed text at the destination.".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn acknowledges(&self, after: &Self, inserted: &str) -> bool {
        match (self.caret, after.caret) {
            (Some(before), Some(end)) => {
                before.checked_add(inserted.len()) == Some(end)
                    && self.text.get(..before) == after.text.get(..before)
                    && after.text.get(before..end) == Some(inserted)
                    && self.text.get(before..) == after.text.get(end..)
            }
            // Some writable controls expose ValuePattern but no caret. Keep
            // exact value acknowledgement for those, without inventing one.
            (None, None) => is_insertion(&self.text, &after.text, inserted),
            _ => false,
        }
    }

    pub fn validate(&self, current: &Self) -> Result<(), String> {
        if self.text != current.text {
            return Err("Destination was edited outside dictation.".into());
        }
        if self.caret != current.caret {
            return Err("Destination cursor moved.".into());
        }
        Ok(())
    }
}

/// Retain a possible spoken-control suffix until it is confirmed as ordinary
/// dictation or stripped by cue resolution. Never type a tentative hypothesis.
pub(crate) fn safe_committed<'a>(text: &'a str, cues: Option<&crate::cue::CueConfig>) -> &'a str {
    let text = text.trim_end();
    let Some(cues) = cues else {
        return text;
    };
    let phrases = [
        cues.end_phrase.as_str(),
        cues.submit_phrase.as_str(),
        cues.cancel_phrase.as_str(),
        "send",
        "submit",
        "enter",
        "send it",
        "submit it",
        "send message",
        "scratch that",
        "delete that",
        "delete last word",
    ];
    let words = phrases
        .iter()
        .map(|p| crate::cue::normalize(p).split_whitespace().count())
        .max()
        .unwrap_or(1);
    let starts = text
        .char_indices()
        .rev()
        .filter(|(i, c)| {
            !c.is_whitespace() && (*i == 0 || text[..*i].ends_with(char::is_whitespace))
        })
        .take(words);
    for (index, _) in starts {
        let suffix = crate::cue::normalize(&text[index..]);
        if !suffix.is_empty()
            && phrases
                .iter()
                .any(|phrase| crate::cue::normalize(phrase).starts_with(&suffix))
        {
            return text[..index].trim_end();
        }
    }
    text
}

impl DesktopStream {
    pub fn start(
        app: AppHandle,
        cancel: Arc<AtomicBool>,
        wait_for_focus: bool,
        terminals: bool,
    ) -> Result<Self, String> {
        let shared = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("desktop-delivery".into())
            .spawn(move || {
                if let Err(failure) = run(&app, &worker, &cancel, wait_for_focus, terminals) {
                    crate::live::emit(&app, crate::live::SessionEvent::DeliveryFailure { failure });
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }
    pub fn publish(&self, text: &str) {
        let (lock, ready) = &*self.shared;
        if let Ok(mut pending) = lock.lock() {
            if pending.finished || pending.cancel {
                return;
            }
            pending.text = text.to_owned();
            ready.notify_one();
        }
    }
    pub fn backspace(&self, count: usize, new_text: &str) {
        let (lock, ready) = &*self.shared;
        if let Ok(mut pending) = lock.lock() {
            if pending.finished || pending.cancel {
                return;
            }
            pending.backspaces = pending.backspaces.saturating_add(count);
            pending.text = new_text.to_owned();
            ready.notify_one();
        }
    }
    pub fn finish_with_submit(&mut self, text: &str, submit: bool) {
        let (lock, ready) = &*self.shared;
        if let Ok(mut pending) = lock.lock() {
            pending.text = text.to_owned();
            pending.submit = submit;
            pending.finished = true;
            ready.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Drop for DesktopStream {
    fn drop(&mut self) {
        if self.thread.is_none() {
            return;
        }
        let (lock, ready) = &*self.shared;
        if let Ok(mut pending) = lock.lock() {
            pending.cancel = true;
            ready.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    app: &AppHandle,
    shared: &(Mutex<Pending>, Condvar),
    cancel: &AtomicBool,
    wait_for_focus: bool,
    terminals: bool,
) -> Result<(), DeliveryFailure> {
    run_delivery(
        shared,
        cancel,
        || crate::platform::Destination::capture(terminals),
        || {
            app.state::<crate::app::AppState>()
                .shortcut_held
                .load(Ordering::Acquire)
                || crate::platform::modifiers_down()
        },
        |event| crate::live::emit(app, event),
        if wait_for_focus {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(3)
        },
    )
}

trait TextTarget {
    fn uses_keyboard(&self) -> bool {
        true
    }
    fn keyboard_blocked(&self) -> Option<bool> {
        None
    }
    fn validate(&self) -> Result<(), String>;
    fn insert(&mut self, text: &str, cancel: &AtomicBool) -> Result<(), String>;
    fn backspace(&mut self, _count: usize, _cancel: &AtomicBool) -> Result<(), String> {
        Err("Spoken delete is not supported for this destination.".into())
    }
    fn submit(&mut self) -> Result<(), String> {
        Err("Spoken submit is not supported for this destination.".into())
    }
}
impl TextTarget for crate::platform::Destination {
    fn uses_keyboard(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.uses_keyboard()
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
        }
    }
    fn keyboard_blocked(&self) -> Option<bool> {
        #[cfg(target_os = "linux")]
        {
            self.keyboard_blocked()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }
    fn validate(&self) -> Result<(), String> {
        self.validate()
    }
    fn insert(&mut self, text: &str, cancel: &AtomicBool) -> Result<(), String> {
        self.insert(text, cancel)
    }
    fn backspace(&mut self, _count: usize, _cancel: &AtomicBool) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        {
            self.backspace(_count, _cancel)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err("Spoken delete is not supported on this platform yet.".into())
        }
    }
    fn submit(&mut self) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        {
            self.submit()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err("Spoken submit is not supported on this platform yet.".into())
        }
    }
}

fn run_delivery<T: TextTarget>(
    shared: &(Mutex<Pending>, Condvar),
    cancel: &AtomicBool,
    mut capture: impl FnMut() -> Result<T, String>,
    blocked: impl Fn() -> bool,
    notify: impl Fn(crate::live::SessionEvent),
    deadline: Duration,
) -> Result<(), DeliveryFailure> {
    let started = Instant::now();
    // Focus acquisition has a deadline, not an unlimited background retarget.
    let mut destination = None;
    let mut ledger = AppendLedger::default();
    let mut modifiers_since: Option<Instant> = None;
    let queue_error = || DeliveryFailure::stopped("Desktop queue failed.".into());
    notify(crate::live::SessionEvent::Delivery {
        state: "waiting".into(),
        message: "Waiting for an editable field…".into(),
    });
    loop {
        let (text, finished, submit, backspaces) = {
            let mut pending = shared.0.lock().map_err(|_| queue_error())?;
            if pending.cancel || cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            if pending.text == ledger.sent && pending.backspaces == 0 && !pending.finished {
                pending = shared
                    .1
                    .wait_timeout(pending, Duration::from_millis(60))
                    .map_err(|_| queue_error())?
                    .0;
                if pending.cancel || cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
            }
            let bs = std::mem::take(&mut pending.backspaces);
            (pending.text.clone(), pending.finished, pending.submit, bs)
        };
        if finished && text.is_empty() && backspaces == 0 {
            return Ok(());
        }
        if destination.is_none() {
            match capture() {
                Ok(target) => {
                    destination = Some(target);
                    notify(crate::live::SessionEvent::Delivery {
                        state: "bound".into(),
                        message: "Desktop target locked.".into(),
                    });
                }
                Err(detail) => {
                    if started.elapsed() >= deadline || finished {
                        return Err(DeliveryFailure::unavailable(detail).progress(
                            DeliveryStage::Discovery,
                            &ledger,
                            &text,
                            0,
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(60));
                    continue;
                }
            }
        }
        let target = destination
            .as_mut()
            .ok_or_else(|| DeliveryFailure::stopped("Desktop target missing.".into()))?;
        target.validate().map_err(|error| {
            DeliveryFailure::stopped(error).progress(DeliveryStage::Validation, &ledger, &text, 0)
        })?;
        // Direct accessibility edits are not key events. For keyboard paths,
        // prefer live modifier state from the same transport when it is provided.
        let transport_blocked = target.keyboard_blocked();
        if target.uses_keyboard() && transport_blocked.unwrap_or_else(&blocked) {
            let since = modifiers_since.get_or_insert_with(Instant::now);
            if finished && since.elapsed() > Duration::from_secs(2) {
                return Err(if transport_blocked.is_some() {
                    crate::app::trace(format_args!(
                        "desktop keyboard blocked reason=modifiers_not_clear"
                    ));
                    DeliveryFailure {
                        message: "Desktop typing stopped: keyboard modifiers weren’t clear.",
                        detail: "Release Ctrl, Alt, Shift and Super before typing. Your transcript is still in Arxell.".into(),
                        ..DeliveryFailure::stopped(String::new())
                    }
                } else {
                    crate::app::trace(format_args!(
                        "desktop keyboard blocked reason=shortcut_release_unverified"
                    ));
                    DeliveryFailure {
                        message: "Desktop typing stopped: shortcut release not detected.",
                        detail: "The desktop did not confirm the shortcut release. Your transcript is still in Arxell.".into(),
                        ..DeliveryFailure::stopped(String::new())
                    }
                }.progress(DeliveryStage::Modifiers, &ledger, &text, 0));
            }
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        modifiers_since = None;
        if backspaces > 0 {
            let bounded = backspaces.min(ledger.sent.chars().count());
            if bounded > 0 {
                if let Err(error) = target.backspace(bounded, cancel) {
                    ledger.fail();
                    return Err(DeliveryFailure::stopped(error).progress(
                        DeliveryStage::Insertion,
                        &ledger,
                        &text,
                        bounded,
                    ));
                }
                ledger.rewind_chars(bounded);
            }
        }
        let suffix: String = ledger
            .suffix(&text)
            .map_err(|error| {
                DeliveryFailure::stopped(error).progress(
                    DeliveryStage::Recognition,
                    &ledger,
                    &text,
                    0,
                )
            })?
            .chars()
            .take(64)
            .collect();
        if !suffix.is_empty() {
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            if let Err(error) = target.insert(&suffix, cancel) {
                ledger.fail();
                return Err(DeliveryFailure::stopped(error).progress(
                    DeliveryStage::Insertion,
                    &ledger,
                    &text,
                    suffix.chars().count(),
                ));
            }
            ledger.acknowledge(&suffix);
        }
        if finished && ledger.sent == text {
            if submit
                && !text.is_empty()
                && let Err(error) = target.submit()
            {
                return Err(DeliveryFailure::stopped(error).progress(
                    DeliveryStage::Insertion,
                    &ledger,
                    &text,
                    0,
                ));
            }
            notify(crate::live::SessionEvent::Delivery {
                state: "complete".into(),
                message: "Desktop typing complete.".into(),
            });
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct MockState {
        text: String,
        inserts: usize,
        uncertain: bool,
    }
    struct MockTarget {
        state: Arc<Mutex<MockState>>,
        focused: Arc<AtomicBool>,
        uses_keyboard: bool,
    }
    impl TextTarget for MockTarget {
        fn uses_keyboard(&self) -> bool {
            self.uses_keyboard
        }
        fn validate(&self) -> Result<(), String> {
            if self.focused.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err("focus changed".into())
            }
        }
        fn insert(&mut self, text: &str, _: &AtomicBool) -> Result<(), String> {
            self.validate()?;
            let mut state = self.state.lock().unwrap();
            state.text.push_str(text);
            state.inserts += 1;
            if state.uncertain {
                Err("acknowledgement lost".into())
            } else {
                Ok(())
            }
        }
    }
    struct Harness {
        shared: Arc<(Mutex<Pending>, Condvar)>,
        cancel: Arc<AtomicBool>,
        focused: Arc<AtomicBool>,
        blocked: Arc<AtomicBool>,
        state: Arc<Mutex<MockState>>,
        captures: Arc<AtomicUsize>,
        bound: std::sync::mpsc::Receiver<()>,
        thread: std::thread::JoinHandle<Result<(), DeliveryFailure>>,
    }
    impl Harness {
        fn new(late_binding: bool, uncertain: bool) -> Self {
            Self::with_transport(late_binding, uncertain, true)
        }
        fn with_transport(late_binding: bool, uncertain: bool, uses_keyboard: bool) -> Self {
            let shared = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
            let cancel = Arc::new(AtomicBool::new(false));
            let focused = Arc::new(AtomicBool::new(true));
            let blocked = Arc::new(AtomicBool::new(false));
            let state = Arc::new(Mutex::new(MockState {
                uncertain,
                ..Default::default()
            }));
            let captures = Arc::new(AtomicUsize::new(0));
            let (bound_tx, bound) = std::sync::mpsc::channel();
            let (s, c, f, b, m, n) = (
                shared.clone(),
                cancel.clone(),
                focused.clone(),
                blocked.clone(),
                state.clone(),
                captures.clone(),
            );
            let thread = std::thread::spawn(move || {
                run_delivery(
                    &s,
                    &c,
                    || {
                        let attempt = n.fetch_add(1, Ordering::AcqRel);
                        if late_binding && attempt < 2 {
                            return Err("user is still choosing a field".into());
                        }
                        Ok(MockTarget {
                            state: m.clone(),
                            focused: f.clone(),
                            uses_keyboard,
                        })
                    },
                    || b.load(Ordering::Acquire),
                    |event| {
                        if matches!(event, crate::live::SessionEvent::Delivery { state, .. } if state == "bound")
                        {
                            let _ = bound_tx.send(());
                        }
                    },
                    Duration::from_secs(2),
                )
            });
            Self {
                shared,
                cancel,
                focused,
                blocked,
                state,
                captures,
                bound,
                thread,
            }
        }
        fn publish(&self, text: &str, finished: bool) {
            let mut pending = self.shared.0.lock().unwrap();
            pending.text = text.to_owned();
            pending.finished = finished;
            self.shared.1.notify_one();
        }
        fn wait_bound(&self) {
            self.bound.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        fn wait_text(&self, text: &str) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while self.state.lock().unwrap().text != text {
                assert!(Instant::now() < deadline, "text was not delivered");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    #[test]
    fn worker_streams_before_finish_and_delivers_only_new_suffixes() {
        let h = Harness::new(false, false);
        h.wait_bound();
        h.publish("Héllo", false);
        h.wait_text("Héllo");
        h.publish("Héllo", false);
        h.publish("Héllo 世界", true);
        h.thread.join().unwrap().unwrap();
        assert_eq!(h.state.lock().unwrap().text, "Héllo 世界");
        assert_eq!(h.captures.load(Ordering::Acquire), 1);
    }
    #[test]
    fn worker_late_binds_after_microphone_click() {
        let h = Harness::new(true, false);
        h.publish("queued words", false);
        h.wait_bound();
        h.wait_text("queued words");
        h.publish("queued words", true);
        h.thread.join().unwrap().unwrap();
        assert_eq!(h.captures.load(Ordering::Acquire), 3);
    }
    #[test]
    fn worker_stops_on_focus_loss_even_between_recognition_updates() {
        let h = Harness::new(false, false);
        h.wait_bound();
        h.focused.store(false, Ordering::Release);
        assert!(h.thread.join().unwrap().is_err());
        assert!(h.state.lock().unwrap().text.is_empty());
        assert_eq!(h.captures.load(Ordering::Acquire), 1);
    }
    #[test]
    fn worker_reports_an_unavailable_target_without_repeating_the_reason() {
        let shared = (
            Mutex::new(Pending {
                text: "test".into(),
                finished: true,
                ..Pending::default()
            }),
            Condvar::new(),
        );
        let reason = "No focused editable field was exposed by the destination.";
        let failure = run_delivery::<MockTarget>(
            &shared,
            &AtomicBool::new(false),
            || Err(reason.into()),
            || false,
            |_| {},
            Duration::ZERO,
        )
        .unwrap_err();
        let event =
            serde_json::to_value(crate::live::SessionEvent::DeliveryFailure { failure }).unwrap();
        assert_eq!(event["kind"], "delivery_failure");
        assert_eq!(event["message"], "Desktop target unavailable.");
        assert_eq!(event["detail"], reason);
    }
    #[test]
    fn worker_never_retries_a_partially_acknowledged_insert() {
        let h = Harness::new(false, true);
        h.wait_bound();
        h.publish("hello", false);
        h.wait_text("hello");
        h.publish("hello world", true);
        let failure = h.thread.join().unwrap().unwrap_err();
        assert_eq!(failure.message, "Desktop typing stopped.");
        assert_eq!(failure.detail, "acknowledgement lost");
        assert_eq!(failure.accepted_characters, 0);
        assert_eq!(failure.uncertain_characters, 5);
        assert!(matches!(failure.stage, DeliveryStage::Insertion));
        assert_eq!(h.state.lock().unwrap().inserts, 1);
    }
    #[test]
    fn worker_cancellation_and_revisions_never_erase_existing_text() {
        let h = Harness::new(false, false);
        h.wait_bound();
        h.publish("original", false);
        h.wait_text("original");
        h.publish("revised", true);
        assert!(h.thread.join().unwrap().is_err());
        assert_eq!(h.state.lock().unwrap().text, "original");
        let h = Harness::new(false, false);
        h.wait_bound();
        h.cancel.store(true, Ordering::Release);
        h.publish("not typed", true);
        h.thread.join().unwrap().unwrap();
        assert!(h.state.lock().unwrap().text.is_empty());
    }
    #[test]
    fn direct_edit_does_not_wait_for_a_missing_shortcut_release() {
        let h = Harness::with_transport(false, false, false);
        h.wait_bound();
        h.blocked.store(true, Ordering::Release);
        h.publish("direct edit", true);
        h.thread.join().unwrap().unwrap();
        assert_eq!(h.state.lock().unwrap().text, "direct edit");
    }
    #[test]
    fn worker_waits_until_activation_modifiers_are_released() {
        let h = Harness::new(false, false);
        h.wait_bound();
        h.blocked.store(true, Ordering::Release);
        h.publish("hello", false);
        std::thread::sleep(Duration::from_millis(90));
        assert!(h.state.lock().unwrap().text.is_empty());
        h.blocked.store(false, Ordering::Release);
        h.wait_text("hello");
        h.publish("hello", true);
        h.thread.join().unwrap().unwrap();
    }
    #[test]
    fn worker_batches_large_unicode_updates_without_truncation() {
        let h = Harness::new(false, false);
        h.wait_bound();
        let text = "héllo 世界 ".repeat(50);
        h.publish(&text, true);
        h.thread.join().unwrap().unwrap();
        assert_eq!(h.state.lock().unwrap().text, text);
        assert!(h.state.lock().unwrap().inserts > 1);
    }

    #[test]
    fn verifies_exact_insertions_without_erasures() {
        assert!(is_insertion("abc", "aXabc", "aX"));
        assert!(is_insertion("aaa", "abaaa", "ba"));
        assert!(is_insertion("héllo", "hé世界llo", "世界"));
        assert!(!is_insertion("hello", "HELLO world", " world"));
        assert!(!is_insertion("abc", "abX", "X"));
    }
    #[test]
    fn windows_waits_for_both_text_and_caret_across_successive_batches() {
        let field = |text: &str, caret| WindowsFieldSnapshot {
            text: text.into(),
            caret,
        };
        let before = field("pré: tail", Some("pré:".len()));
        let first = field("pré: 世界🌎 tail", Some("pré: 世界🌎".len()));
        let stale_caret = field(&first.text, before.caret);
        assert!(!before.acknowledges(&stale_caret, " 世界🌎"));
        assert!(first.validate(&stale_caret).is_err());
        let mut observations = [Some(stale_caret), None, Some(first)].into_iter();
        let acknowledged = before
            .await_acknowledgement(" 世界🌎", Duration::from_secs(2), || {
                Ok(observations.next().expect("no further samples"))
            })
            .unwrap();
        assert!(observations.next().is_none());
        let second = field("pré: 世界🌎 encore tail", Some("pré: 世界🌎 encore".len()));
        assert!(acknowledged.acknowledges(&second, " encore"));
        assert!(!acknowledged.acknowledges(&second, " another"));
    }

    #[test]
    fn windows_rejects_wrong_insertion_position_or_changed_destination_text() {
        let before = WindowsFieldSnapshot {
            text: "ab".into(),
            caret: Some(1),
        };
        let wrong_position = WindowsFieldSnapshot {
            text: "abX".into(),
            caret: Some(3),
        };
        assert!(!before.acknowledges(&wrong_position, "X"));
        assert!(before.validate(&wrong_position).is_err());
        assert!(
            before
                .await_acknowledgement("X", Duration::ZERO, || Ok(None))
                .is_err()
        );
        let value_only = WindowsFieldSnapshot {
            caret: None,
            ..before
        };
        let after = WindowsFieldSnapshot {
            caret: None,
            ..wrong_position
        };
        assert!(value_only.acknowledges(&after, "X"));
        assert!(!value_only.acknowledges(&after, "Y"));
    }

    #[test]
    fn spoken_control_suffixes_are_never_typed_early() {
        let cue = crate::cue::CueConfig::default();
        assert_eq!(
            safe_committed("Please check the build over", Some(&cue)),
            "Please check the build"
        );
        assert_eq!(safe_committed("over", Some(&cue)), "");
        assert_eq!(
            safe_committed("Look over this code", Some(&cue)),
            "Look over this code"
        );
        assert_eq!(safe_committed("ordinary text", Some(&cue)), "ordinary text");
        assert_eq!(safe_committed("over", None), "over");
        let mut cue = cue;
        cue.end_phrase = "finish dictation".into();
        assert_eq!(safe_committed("hello finish  dicta", Some(&cue)), "hello");
        assert_eq!(
            safe_committed("hello finish dictation", Some(&cue)),
            "hello"
        );
    }
    #[test]
    fn suffixes_are_unicode_safe_and_never_duplicate() {
        let mut ledger = AppendLedger::default();
        assert_eq!(ledger.suffix("Héllo").unwrap(), "Héllo");
        ledger.acknowledge("Héllo");
        assert_eq!(ledger.suffix("Héllo").unwrap(), "");
        assert_eq!(ledger.suffix("Héllo 世界").unwrap(), " 世界");
        assert!(ledger.suffix("Hello 世界").is_err());
    }
    #[test]
    fn uncertain_insert_is_not_retried() {
        let mut ledger = AppendLedger::default();
        ledger.fail();
        assert!(ledger.suffix("hello").is_err());
    }
    #[test]
    fn terminal_text_cannot_send_control_keys_or_escape_sequences() {
        assert_eq!(
            keyboard_text("hello\nworld\r\t\x1b[200~\0\x7f\u{85}"),
            "hello world  [200~"
        );
        assert_eq!(keyboard_text("héllo 世界"), "héllo 世界");
    }
}
