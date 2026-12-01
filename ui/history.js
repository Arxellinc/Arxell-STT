// Host-owned transcript persistence. Rust keeps the draft and history in a
// crash-safe journal; this module is a thin paged view over those commands.
// IndexedDB is read once for migration, then left untouched if the read fails.
const LEGACY_DATABASE = "arxell-transcripts";
const LEGACY_LIMIT = 10_000;

function call(name, args) {
  const invoke = globalThis.window?.__TAURI__?.core?.invoke;
  if (!invoke) throw new Error("Transcript storage is unavailable outside the desktop app.");
  return invoke(name, args);
}

let migration;
function ensureMigrated() {
  if (!migration) {
    migration = migrate().catch((error) => {
      // A later retry may still succeed after a transient storage failure.
      migration = null;
      throw error;
    });
  }
  return migration;
}

async function migrate() {
  const page = await call("transcript_load", { count: 1 });
  if (page.migrated) return;
  let draft = null;
  let history = [];
  let complete = true;
  try {
    ({ draft, history } = await readLegacy());
  } catch (error) {
    // Do not delete the old database: it may still be readable by a later
    // release or a manual recovery tool. New transcripts use the host store.
    complete = false;
    console.warn("Old transcript migration failed; the original database was preserved.", error);
  }
  await call("transcript_import", { draft, history });
  if (complete) {
    try { globalThis.indexedDB?.deleteDatabase(LEGACY_DATABASE); } catch {}
  }
}

function readLegacy() {
  if (!globalThis.indexedDB) return Promise.resolve({ draft: null, history: [] });
  return new Promise((resolve, reject) => {
    const request = globalThis.indexedDB.open(LEGACY_DATABASE);
    let settled = false;
    const finish = (error, value) => {
      if (settled) return;
      settled = true;
      if (error) reject(error);
      else resolve(value);
    };
    request.onerror = () => finish(request.error || new Error("Old transcript storage could not be opened."));
    request.onblocked = () => finish(new Error("Close other app windows to migrate transcript storage."));
    request.onupgradeneeded = () => {
      // Opening a missing database creates an empty one; it has no stores and
      // is treated as no legacy data. Never create stores in the host's format.
    };
    request.onsuccess = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains("draft") || !db.objectStoreNames.contains("history")) {
        db.close();
        finish(null, { draft: null, history: [] });
        return;
      }
      let transaction;
      try {
        transaction = db.transaction(["draft", "history"], "readonly");
      } catch (error) {
        db.close();
        finish(error);
        return;
      }
      let draft = null;
      const history = [];
      transaction.oncomplete = () => {
        db.close();
        finish(null, { draft, history: history.reverse() });
      };
      transaction.onerror = transaction.onabort = () => {
        db.close();
        finish(transaction.error || new Error("Old transcript storage could not be read."));
      };
      try {
        const draftRequest = transaction.objectStore("draft").get("current");
        draftRequest.onsuccess = () => { draft = draftRequest.result ?? null; };
        const historyRequest = transaction.objectStore("history").openCursor(null, "prev");
        historyRequest.onsuccess = () => {
          const cursor = historyRequest.result;
          if (!cursor || history.length >= LEGACY_LIMIT) return;
          history.push({
            id: Number(cursor.key) || 0,
            text: String(cursor.value?.text ?? ""),
            date: String(cursor.value?.date ?? ""),
          });
          cursor.continue();
        };
      } catch (error) {
        try { transaction.abort(); } catch {}
        finish(error);
      }
    };
  });
}

async function read(count) {
  await ensureMigrated();
  return call("transcript_load", { count });
}

export async function clearHistory() {
  await ensureMigrated();
  return call("transcript_clear_history");
}

export async function deleteHistoryEntry(id) {
  await ensureMigrated();
  return call("transcript_delete_entry", { id });
}

export async function trimHistory(limit) {
  await ensureMigrated();
  return call("transcript_trim_history", { limit });
}

// Archive and replacement are one host transaction: a failure leaves the old
// draft and history unchanged, and the recovery queue retries the same record.
export async function replaceDraft(previous, next, limit) {
  await ensureMigrated();
  return call("transcript_replace_draft", { previous: previous ?? null, next, limit });
}

export async function saveDraft(entry) {
  await ensureMigrated();
  return call("transcript_save_draft", { entry });
}

export async function loadDraft() {
  const page = await read(1);
  return page.draft ?? undefined;
}

export async function loadHistory(count) {
  const page = await read(count);
  return { entries: page.entries, hasMore: page.hasMore };
}
