import assert from "node:assert/strict";
import test from "node:test";

// Minimal legacy IndexedDB surface used by ui/history.js. Cursor direction is
// honoured so the migration order can be checked without a browser.
function installLegacy({ draft = null, entries = [], failOpen = false } = {}) {
  const deleted = [];
  const db = {
    objectStoreNames: { contains: (name) => name === "draft" || name === "history" },
    close() {},
    transaction() {
      const transaction = { error: null };
      transaction.objectStore = (name) => ({
        get() {
          const request = { result: undefined };
          queueMicrotask(() => { request.result = draft; request.onsuccess?.(); });
          return request;
        },
        openCursor(_range, direction) {
          const ordered = direction === "prev" ? [...entries].reverse() : [...entries];
          const request = { result: null };
          let index = 0;
          const step = () => {
            if (index >= ordered.length) request.result = null;
            else {
              const entry = ordered[index++];
              request.result = {
                key: entry.key,
                value: entry.value,
                continue: () => queueMicrotask(step),
              };
            }
            request.onsuccess?.();
          };
          queueMicrotask(step);
          return request;
        },
      });
      // Cursor steps are microtasks, so they finish before this timer.
      setTimeout(() => transaction.oncomplete?.(), 0);
      return transaction;
    },
  };
  globalThis.indexedDB = {
    open() {
      const request = { result: db };
      setTimeout(() => {
        if (failOpen) {
          request.error = new Error("Synthetic IndexedDB open failure");
          request.onerror?.();
        } else {
          request.onupgradeneeded?.();
          request.onsuccess?.();
        }
      }, 0);
      return request;
    },
    deleteDatabase(name) {
      deleted.push(name);
      return {};
    },
  };

  const calls = [];
  const host = { draft: null, history: [], migrated: false, nextId: 1 };
  globalThis.window = {
    __TAURI__: {
      core: {
        invoke: async (name, args = {}) => {
          calls.push([name, args]);
          if (name === "transcript_load") {
            const count = Math.max(1, Number(args.count) || 1);
            const start = Math.max(0, host.history.length - count);
            return {
              draft: host.draft,
              entries: host.history.slice(start),
              hasMore: start > 0,
              migrated: host.migrated,
            };
          }
          if (name === "transcript_import") {
            host.draft = args.draft;
            host.history = (args.history || []).map((entry, index) => ({
              id: index + 1,
              text: entry.text,
              date: entry.date,
            }));
            host.nextId = host.history.length + 1;
            host.migrated = true;
            return;
          }
          throw new Error(`Unexpected command: ${name}`);
        },
      },
    },
  };
  return { calls, host, deleted };
}

test("legacy IndexedDB is imported once, in order, then deleted", async () => {
  const { calls, host, deleted } = installLegacy({
    draft: { text: "legacy draft", date: "d", sessionKey: "old", revision: 2, interrupted: true },
    entries: [
      { key: 1, value: { text: "one", date: "d1" } },
      { key: 2, value: { text: "two", date: "d2" } },
    ],
  });
  const store = await import("../ui/history.js?import-success");

  assert.equal((await store.loadDraft()).text, "legacy draft");
  assert.deepEqual((await store.loadHistory(10)).entries.map((entry) => entry.text), ["one", "two"]);
  assert.equal(host.draft.text, "legacy draft");
  assert.equal(host.migrated, true);

  const imports = calls.filter(([name]) => name === "transcript_import");
  assert.equal(imports.length, 1);
  assert.equal(imports[0][1].draft.text, "legacy draft");
  assert.deepEqual(imports[0][1].history.map((entry) => entry.text), ["one", "two"]);
  assert.deepEqual(deleted, ["arxell-transcripts"]);

  // Later reads must not import again.
  await store.loadHistory(1);
  assert.equal(calls.filter(([name]) => name === "transcript_import").length, 1);
});

test("a failed legacy read still enables host storage and preserves the old database", async () => {
  const warnings = [];
  const realWarn = console.warn;
  console.warn = (...args) => warnings.push(args);
  try {
    const { calls, host, deleted } = installLegacy({ failOpen: true });
    const store = await import("../ui/history.js?import-failure");

    assert.equal(await store.loadDraft(), undefined);
    assert.equal(host.migrated, true);
    assert.deepEqual(deleted, []);
    const imports = calls.filter(([name]) => name === "transcript_import");
    assert.equal(imports.length, 1);
    assert.deepEqual(imports[0][1], { draft: null, history: [] });
    assert.equal(warnings.length, 1);
  } finally {
    console.warn = realWarn;
  }
});
