import assert from "node:assert/strict";
import test from "node:test";
import { setTimeout as wait } from "node:timers/promises";
import { TranscriptRecovery } from "../ui/recovery.js";

function fixture(overrides = {}) {
  const writes = [], errors = [];
  const recovery = new TranscriptRecovery({
    delay: 10,
    saveDraft: async entry => { writes.push(["draft", entry.text]); },
    replaceDraft: async (old, next) => { writes.push(["transition", old?.text, next.text]); },
    error: error => errors.push(String(error)),
    ...overrides,
  });
  return { recovery, writes, errors };
}

test("continuous updates are throttled, not indefinitely debounced", async () => {
  const { recovery, writes } = fixture();
  for (let i = 0; i < 12; i++) {
    recovery.checkpoint({ text: `live ${i}` });
    await wait(5);
  }
  await recovery.flush();
  assert.ok(writes.length >= 2);
  assert.deepEqual(writes.at(-1), ["draft", "live 11"]);
});

test("a failed transition blocks later writes until retry, without duplicate archives", async () => {
  let fail = true;
  const { recovery, writes, errors } = fixture({
    replaceDraft: async (old, next) => {
      if (fail) throw Error("disk unavailable");
      writes.push(["transition", old.text, next.text]);
    },
  });
  recovery.begin({ text: "previous" }, { text: "" }, 10);
  assert.equal(await recovery.flush(), false);
  recovery.checkpoint({ text: "new live text" });
  assert.equal(await recovery.flush(), false);
  assert.equal(writes.length, 0);
  assert.equal(errors.length, 1);
  fail = false;
  assert.equal(await recovery.retry(), true);
  assert.deepEqual(writes, [["transition", "previous", ""], ["draft", "new live text"]]);
  await recovery.retry();
  assert.equal(writes.length, 2);
});

test("checkpoints never replace the in-flight write or jump across transitions", async () => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const { recovery, writes } = fixture({ saveDraft: async entry => {
    if (entry.text === "old") await gate;
    writes.push(["draft", entry.text]);
  } });
  recovery.checkpoint({ text: "old" });
  const first = recovery.flush();
  await Promise.resolve();
  recovery.checkpoint({ text: "latest old" });
  recovery.flush();
  recovery.begin({ text: "latest old" }, { text: "new" }, 10);
  recovery.checkpoint({ text: "newer" });
  recovery.flush();
  release();
  await first;
  assert.deepEqual(writes, [["draft", "old"], ["draft", "latest old"], ["transition", "latest old", "new"], ["draft", "newer"]]);
});

test("begin captures its input and supersedes a pending old-session timer", async () => {
  const { recovery, writes } = fixture();
  recovery.checkpoint({ text: "stale pending" });
  const next = { text: "new" };
  recovery.begin({ text: "latest old" }, next, 10);
  next.text = "mutated outside recovery";
  await recovery.flush();
  await wait(20);
  assert.deepEqual(writes, [["transition", "latest old", "new"]]);
});
