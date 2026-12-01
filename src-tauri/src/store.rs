//! Host-owned transcript persistence. One JSONL journal in app-data is the
//! source of truth for the current draft and paged history.
//!
//! Writes are synchronous and acknowledged: a command returns only after its
//! record is flushed and `fsync`ed, so the WebView recovery queue can keep a
//! failed checkpoint at its head instead of assuming an asynchronous write
//! succeeded. Archive/new-draft transitions are one journal record, and
//! retention/clear/import operations rewrite a synced temporary file and
//! rename it, so a crash exposes either the old or the new snapshot.
//!
//! The journal is compacted at startup, when it exceeds a bounded size, and
//! after history-wide operations. Reads come from the in-memory replay, skip
//! corrupt or unknown lines instead of losing every transcript, and never
//! block on a writer thread. Text is capped and the file is created `0600`.
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

const MAX_ENTRIES: usize = 10_000;
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
const COMPACT_AFTER_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftEntry {
    pub text: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub session_key: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub resume_original: String,
    #[serde(default)]
    pub interrupted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    #[serde(default)]
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub date: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub draft: Option<DraftEntry>,
    pub entries: Vec<HistoryEntry>,
    pub has_more: bool,
    pub migrated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "camelCase")]
enum Event {
    Snapshot {
        draft: Option<DraftEntry>,
        history: Vec<HistoryEntry>,
        #[serde(default)]
        migrated: bool,
    },
    Draft {
        entry: DraftEntry,
    },
    Transition {
        previous: Option<DraftEntry>,
        next: DraftEntry,
        limit: u32,
    },
}

#[derive(Default, Clone)]
struct State {
    draft: Option<DraftEntry>,
    history: Vec<HistoryEntry>,
    migrated: bool,
    next_id: u64,
}

impl State {
    fn apply(&mut self, event: Event) {
        match event {
            Event::Snapshot {
                draft,
                history,
                migrated,
            } => {
                self.draft = draft;
                self.history = history;
                self.migrated = migrated;
                self.normalize();
            }
            Event::Draft { entry } => self.draft = Some(entry),
            Event::Transition {
                previous,
                next,
                limit,
            } => {
                self.archive(previous, limit);
                self.draft = Some(next);
            }
        }
    }

    fn archive(&mut self, previous: Option<DraftEntry>, limit: u32) {
        if let Some(previous) = previous.filter(|entry| !entry.text.trim().is_empty()) {
            let id = self.next_id.max(1);
            self.next_id = id.saturating_add(1);
            self.history.push(HistoryEntry {
                id,
                text: previous.text,
                date: previous.date,
            });
            self.retain(limit);
        }
    }

    /// `0` means unlimited in the UI; the on-disk cap still applies.
    fn retain(&mut self, limit: u32) {
        let limit = if limit == 0 {
            MAX_ENTRIES
        } else {
            (limit as usize).min(MAX_ENTRIES)
        };
        if self.history.len() > limit {
            let excess = self.history.len() - limit;
            self.history.drain(..excess);
        }
    }

    /// Drop unusable entries, make IDs strictly increasing while preserving
    /// order, and re-derive the next ID after a replay or import.
    fn normalize(&mut self) {
        self.history.retain(|entry| !entry.text.trim().is_empty());
        self.history.sort_by_key(|entry| entry.id);
        let mut next = 1;
        for entry in &mut self.history {
            if entry.id < next {
                entry.id = next;
            }
            next = entry.id.saturating_add(1);
        }
        if self.history.len() > MAX_ENTRIES {
            let excess = self.history.len() - MAX_ENTRIES;
            self.history.drain(..excess);
        }
        self.next_id = self
            .history
            .last()
            .map_or(1, |entry| entry.id.saturating_add(1));
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.text.len() > MAX_TEXT_BYTES)
        {
            self.draft = None;
        }
    }
}

struct Inner {
    file: File,
    path: PathBuf,
    state: State,
}

impl Inner {
    fn append(&mut self, event: &Event) -> Result<(), String> {
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|e| format!("Transcript storage is unavailable: {e}"))?;
        let mut writer = BufWriter::new(&mut self.file);
        serde_json::to_writer(&mut writer, event).map_err(|e| e.to_string())?;
        writer.write_all(b"\n").map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
        drop(writer);
        self.file
            .sync_all()
            .map_err(|e| format!("Transcript storage could not be flushed: {e}"))
    }

    /// Rewrite a complete snapshot through a synced temporary file. A crash
    /// leaves either the previous journal or the new one, never a truncation.
    fn compact(&mut self, state: &State) -> Result<(), String> {
        self.file
            .sync_all()
            .map_err(|e| format!("Transcript storage could not be flushed: {e}"))?;
        let temporary = self.path.with_extension("jsonl.tmp");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&temporary)
            .map_err(|e| format!("Transcript storage is unavailable: {e}"))?;
        let mut writer = BufWriter::new(file);
        let snapshot = Event::Snapshot {
            draft: state.draft.clone(),
            history: state.history.clone(),
            migrated: state.migrated,
        };
        serde_json::to_writer(&mut writer, &snapshot).map_err(|e| e.to_string())?;
        writer.write_all(b"\n").map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
        writer
            .into_inner()
            .map_err(|e| e.to_string())?
            .sync_all()
            .map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, &self.path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if let Some(directory) = self.path.parent()
            && let Ok(directory) = File::open(directory)
        {
            // Rename durability matters on power loss; failure here does not
            // invalidate the already-complete temporary file.
            let _ = directory.sync_all();
        }
        self.file = open_journal(&self.path)?;
        Ok(())
    }

    /// Compaction is a space optimization; a failure after a durable append
    /// must not report the write itself as lost.
    fn compact_if_needed(&mut self) {
        let oversized = self
            .file
            .metadata()
            .is_ok_and(|metadata| metadata.len() > COMPACT_AFTER_BYTES);
        if oversized {
            let state = self.state.clone();
            if let Err(error) = self.compact(&state) {
                crate::app::trace(format_args!("transcript compaction deferred: {error}"));
            }
        }
    }
}

pub struct Store {
    inner: Mutex<Inner>,
    /// Held for the process lifetime so two profiles that resolve to the same
    /// app-data directory cannot append to one journal concurrently.
    _lock: File,
}

impl Store {
    pub fn start(directory: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
        }
        let lock_path = directory.join("transcripts.lock");
        if std::fs::symlink_metadata(&lock_path).is_ok_and(|metadata| !metadata.is_file()) {
            return Err("Transcript lock must be a regular file, not a link or device.".into());
        }
        let mut lock_options = OpenOptions::new();
        lock_options
            .read(true)
            .write(true)
            .create(true)
            .truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            lock_options.mode(0o600);
        }
        let lock = lock_options
            .open(&lock_path)
            .map_err(|e| format!("Transcript storage is unavailable: {e}"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(
                    "Transcript storage is already in use by another Arxell process.".into(),
                );
            }
            Err(error) => return Err(format!("Could not lock transcript storage: {error}")),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = lock.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        let path = directory.join("transcripts.jsonl");
        let mut file = open_journal(&path)?;
        let state = replay(&mut file)?;
        let mut inner = Inner { file, path, state };
        // Startup compaction drops corrupt/partial records and bounds growth.
        let state = inner.state.clone();
        inner.compact(&state)?;
        Ok(Self {
            inner: Mutex::new(inner),
            _lock: lock,
        })
    }

    pub fn load(&self, count: usize) -> Result<Page, String> {
        let inner = self.lock()?;
        let count = count.clamp(1, MAX_ENTRIES);
        let total = inner.state.history.len();
        let start = total.saturating_sub(count);
        Ok(Page {
            draft: inner.state.draft.clone(),
            entries: inner.state.history[start..].to_vec(),
            has_more: start > 0,
            migrated: inner.state.migrated,
        })
    }

    pub fn save_draft(&self, entry: DraftEntry) -> Result<(), String> {
        check_text(&entry.text)?;
        let mut inner = self.lock()?;
        // Continuous events can produce identical checkpoints; do not grow the
        // journal or fsync for text that is already durable.
        if inner.state.draft.as_ref() == Some(&entry) {
            return Ok(());
        }
        let event = Event::Draft {
            entry: entry.clone(),
        };
        inner.append(&event)?;
        inner.state.apply(event);
        inner.compact_if_needed();
        Ok(())
    }

    pub fn replace_draft(
        &self,
        previous: Option<DraftEntry>,
        next: DraftEntry,
        limit: u32,
    ) -> Result<(), String> {
        check_text(&next.text)?;
        if let Some(previous) = previous.as_ref() {
            check_text(&previous.text)?;
        }
        let mut inner = self.lock()?;
        let event = Event::Transition {
            previous,
            next,
            limit,
        };
        inner.append(&event)?;
        inner.state.apply(event);
        inner.compact_if_needed();
        Ok(())
    }

    pub fn trim_history(&self, limit: u32) -> Result<(), String> {
        let mut inner = self.lock()?;
        let mut next = inner.state.clone();
        next.retain(limit);
        inner.compact(&next)?;
        inner.state = next;
        Ok(())
    }

    pub fn clear_history(&self) -> Result<(), String> {
        let mut inner = self.lock()?;
        let mut next = inner.state.clone();
        next.history.clear();
        inner.compact(&next)?;
        inner.state = next;
        Ok(())
    }

    pub fn delete_entry(&self, id: u64) -> Result<(), String> {
        let mut inner = self.lock()?;
        let mut next = inner.state.clone();
        let before = next.history.len();
        next.history.retain(|entry| entry.id != id);
        if next.history.len() != before {
            inner.compact(&next)?;
            inner.state = next;
        }
        Ok(())
    }

    /// One-time import from the previous WebView IndexedDB store. It refuses
    /// to merge into an existing host store: the caller must migrate before
    /// writing a new draft.
    pub fn import(
        &self,
        draft: Option<DraftEntry>,
        history: Vec<HistoryEntry>,
    ) -> Result<(), String> {
        let mut inner = self.lock()?;
        if inner.state.migrated || inner.state.draft.is_some() || !inner.state.history.is_empty() {
            return Err(
                "Transcript storage already contains data; migration was not applied.".into(),
            );
        }
        if let Some(draft) = draft.as_ref() {
            check_text(&draft.text)?;
        }
        for entry in &history {
            check_text(&entry.text)?;
        }
        let mut state = State {
            draft,
            history,
            migrated: true,
            next_id: 1,
        };
        state.normalize();
        // Legacy keys are ordering metadata, not stable IDs. Renumber so the
        // host store starts with a dense, predictable sequence.
        for (index, entry) in state.history.iter_mut().enumerate() {
            entry.id = index as u64 + 1;
        }
        state.next_id = state.history.len() as u64 + 1;
        inner.compact(&state)?;
        inner.state = state;
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, String> {
        self.inner
            .lock()
            .map_err(|_| "Transcript storage lock failed.".to_string())
    }
}

fn check_text(text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT_BYTES {
        return Err("Transcript exceeds the local storage limit.".into());
    }
    Ok(())
}

fn open_journal(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|e| format!("Transcript storage is unavailable: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    file.seek(SeekFrom::End(0))
        .map_err(|e| format!("Transcript storage is unavailable: {e}"))?;
    Ok(file)
}

fn replay(file: &mut File) -> Result<State, String> {
    file.seek(SeekFrom::Start(0))
        .map_err(|e| format!("Transcript storage is unavailable: {e}"))?;
    let mut state = State::default();
    for line in BufReader::new(&*file).lines() {
        let line = line.map_err(|e| format!("Transcript storage could not be read: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(event) = serde_json::from_str::<Event>(&line) {
            state.apply(event);
        }
        // Unknown, corrupt, or partially written lines are skipped. One bad
        // line must not make every other transcript unrecoverable.
    }
    state.normalize();
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "arxell-store-{label}-{}-{}",
            std::process::id(),
            getrandom::u64().unwrap()
        ))
    }

    fn entry(text: &str, key: &str, revision: u64, interrupted: bool) -> DraftEntry {
        DraftEntry {
            text: text.into(),
            date: "2026-11-30T00:00:00Z".into(),
            session_key: key.into(),
            revision,
            prefix: String::new(),
            resume_original: String::new(),
            interrupted,
        }
    }

    #[test]
    fn append_transition_and_reopen_preserve_draft_and_history() {
        let directory = directory("reopen");
        {
            let store = Store::start(&directory).unwrap();
            store.save_draft(entry("live text", "s1", 4, true)).unwrap();
            store
                .replace_draft(
                    Some(entry("live text", "s1", 4, false)),
                    entry("", "s2", 0, true),
                    10,
                )
                .unwrap();
            let page = store.load(10).unwrap();
            assert_eq!(page.draft.unwrap().session_key, "s2");
            assert_eq!(page.entries.len(), 1);
            assert_eq!(page.entries[0].text, "live text");
        }
        let store = Store::start(&directory).unwrap();
        let page = store.load(10).unwrap();
        assert_eq!(page.draft.unwrap().session_key, "s2");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].text, "live text");
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn corrupt_lines_are_skipped_and_rewritten_at_startup() {
        let directory = directory("corrupt");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("transcripts.jsonl");
        std::fs::write(
            &path,
            "{\"record\":\"snapshot\",\"draft\":{\"text\":\"base\",\"sessionKey\":\"s\"},\
             \"history\":[{\"id\":1,\"text\":\"one\",\"date\":\"d1\"},\
             {\"id\":2,\"text\":\"two\",\"date\":\"d2\"}],\"migrated\":true}\n\
             not json at all\n\
             {\"record\":\"unknown\"}\n\
             {\"record\":\"draft\",\"entry\":{\"text\":\"partial\",\"sessionKey\":\"s\"}",
        )
        .unwrap();
        let store = Store::start(&directory).unwrap();
        let page = store.load(10).unwrap();
        assert_eq!(page.draft.unwrap().text, "base");
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[1].text, "two");
        assert!(page.migrated);
        let rewritten = std::fs::read_to_string(&path).unwrap();
        assert!(!rewritten.contains("not json"));
        assert_eq!(rewritten.lines().count(), 1);
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn retention_and_clear_remove_only_history() {
        let directory = directory("retention");
        let store = Store::start(&directory).unwrap();
        for index in 0..5 {
            let text = format!("entry {index}");
            store
                .replace_draft(
                    Some(entry(&text, "s", index, false)),
                    entry("", "n", index, true),
                    2,
                )
                .unwrap();
        }
        let page = store.load(10).unwrap();
        assert_eq!(
            page.entries
                .iter()
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            ["entry 3", "entry 4"]
        );
        store.clear_history().unwrap();
        let page = store.load(10).unwrap();
        assert!(page.entries.is_empty());
        assert_eq!(page.draft.unwrap().session_key, "n");
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn pagination_returns_newest_entries_in_chronological_order() {
        let directory = directory("page");
        let store = Store::start(&directory).unwrap();
        let history = (1..=110)
            .map(|id| HistoryEntry {
                id,
                text: format!("entry {id}"),
                date: "d".into(),
            })
            .collect();
        store.import(None, history).unwrap();
        let page = store.load(3).unwrap();
        assert!(page.has_more);
        assert_eq!(
            page.entries
                .iter()
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            ["entry 108", "entry 109", "entry 110"]
        );
        assert_eq!(page.entries[2].id, 110);
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn import_is_one_time_and_marks_migration() {
        let directory = directory("import");
        let store = Store::start(&directory).unwrap();
        assert!(!store.load(1).unwrap().migrated);
        store
            .import(
                Some(entry("legacy draft", "old", 3, true)),
                vec![HistoryEntry {
                    id: 99,
                    text: "legacy history".into(),
                    date: "d".into(),
                }],
            )
            .unwrap();
        let page = store.load(10).unwrap();
        assert!(page.migrated);
        assert_eq!(page.draft.unwrap().text, "legacy draft");
        assert_eq!(page.entries[0].id, 1);
        assert!(
            store
                .import(None, Vec::new())
                .unwrap_err()
                .contains("already contains data")
        );
        drop(store);
        let store = Store::start(&directory).unwrap();
        assert!(store.load(1).unwrap().migrated);
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn trim_history_compacts_and_keeps_the_draft() {
        let directory = directory("trim");
        let store = Store::start(&directory).unwrap();
        store
            .import(
                Some(entry("keep me", "s", 1, false)),
                (1..=5)
                    .map(|id| HistoryEntry {
                        id,
                        text: format!("entry {id}"),
                        date: "d".into(),
                    })
                    .collect(),
            )
            .unwrap();
        store.trim_history(2).unwrap();
        let page = store.load(10).unwrap();
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[1].text, "entry 5");
        assert_eq!(page.draft.unwrap().text, "keep me");
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn oversized_text_is_rejected_without_changing_state() {
        let directory = directory("limit");
        let store = Store::start(&directory).unwrap();
        store.save_draft(entry("kept", "s", 1, true)).unwrap();
        assert!(
            store
                .save_draft(entry(&"x".repeat(MAX_TEXT_BYTES + 1), "s", 2, true))
                .is_err()
        );
        assert_eq!(store.load(1).unwrap().draft.unwrap().text, "kept");
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn identical_checkpoints_are_not_rewritten() {
        let directory = directory("dedup");
        let store = Store::start(&directory).unwrap();
        let entry = entry("same text", "s", 1, true);
        store.save_draft(entry.clone()).unwrap();
        let size = std::fs::metadata(directory.join("transcripts.jsonl"))
            .unwrap()
            .len();
        store.save_draft(entry).unwrap();
        assert_eq!(
            std::fs::metadata(directory.join("transcripts.jsonl"))
                .unwrap()
                .len(),
            size
        );
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_second_store_cannot_share_the_same_directory() {
        let directory = directory("lock");
        let store = Store::start(&directory).unwrap();
        assert!(
            Store::start(&directory)
                .err()
                .unwrap()
                .contains("already in use")
        );
        drop(store);
        Store::start(&directory).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn journal_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let directory = directory("mode");
        let store = Store::start(&directory).unwrap();
        store.save_draft(entry("private", "s", 1, true)).unwrap();
        let mode = std::fs::metadata(directory.join("transcripts.jsonl"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        drop(store);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
