// Opt-in real CPU model/HTTP acceptance with the official OpenAI Node client.
// No desktop, microphone, installed service, cloud call or persistent key.
// node tests/rest-client.mjs --binary target/debug/voiced --sdk /path/to/openai/index.mjs
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { createReadStream } from "node:fs";
import { request as httpRequest } from "node:http";
import { once } from "node:events";
import { resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const options = new Map();
for (let i = 2; i < process.argv.length; i += 2) options.set(process.argv[i], process.argv[i + 1]);
assert(options.get("--binary") && options.get("--sdk"), "--binary and --sdk are required");
const { default: OpenAI } = await import(pathToFileURL(resolve(options.get("--sdk"))).href);
const token = randomBytes(32).toString("hex");
assert(!(options.get("--bundle") && options.get("--model")), "choose --bundle or --model");
const modelArgs = options.get("--bundle") ? ["--bundle", resolve(options.get("--bundle"))] : ["--model", options.get("--model") || resolve(root, "models/parakeet-unified-en-0.6b-Q4_K_M.gguf")];
const child = spawn(resolve(options.get("--binary")), [...modelArgs, "--backend", "cpu", "serve", "--http", "127.0.0.1:0"], {
  cwd: root, env: { ...process.env, ARXELL_API_TOKEN: token }, stdio: ["ignore", "pipe", "pipe"],
});
const exited = once(child, "exit");
const lines = createInterface({ input: child.stderr });
let stdout = "";
child.stdout.on("data", data => { stdout += data; });
let phase = "startup";
try {
  const address = await Promise.race([
    (async () => {
      for await (const line of lines) {
        const match = line.match(/authenticated HTTP listening on (http:\/\/127\.0\.0\.1:\d+)/);
        if (match) return match[1];
      }
      throw new Error("worker exited before listening");
    })(),
    new Promise((_, reject) => { const timer = setTimeout(() => reject(new Error("worker startup timed out")), 60000); timer.unref(); }),
  ]);
  const headers = { Authorization: `Bearer ${token}` };
  const client = new OpenAI({ baseURL: `${address}/v1`, apiKey: token, maxRetries: 0, timeout: 200000 });
  phase = "model listing and authorization";
  const models = await client.models.list();
  assert.equal(models.data.length, 1);
  const model = models.data[0].id;
  assert.equal(model, "parakeet-unified-en-0.6b");
  const health = () => fetch(`${address}/health`, { headers }).then(response => response.json());
  assert.equal((await health()).capabilities.streaming, false);
  assert.equal((await fetch(`${address}/health`)).status, 401);
  assert.equal((await fetch(`${address}/health`, { headers: { Authorization: "Bearer wrong" } })).status, 401);
  assert.equal((await fetch(`${address}/health`, { headers: { ...headers, Origin: "https://evil.invalid" } })).status, 403);
  // fetch normalizes Host in some Node versions; use HTTP directly so this
  // assertion tests an actual hostile wire header, not a rewritten request.
  const hostileHost = await new Promise((resolve, reject) => {
    const request = httpRequest(`${address}/health`, { headers: { ...headers, Host: "evil.invalid" } }, response => {
      response.resume(); response.on("end", () => resolve(response.statusCode));
    });
    request.on("error", reject); request.end();
  });
  assert.equal(hostileHost, 403);
  const fixture = resolve(root, "tests/fixtures/jfk.wav");
  const transcribe = (extra = {}, requestOptions = {}) => client.audio.transcriptions.create({ model, file: createReadStream(fixture), language: "en", ...extra }, requestOptions);
  phase = "JSON transcription";
  const json = await transcribe();
  assert.match(json.text.toLowerCase(), /ask not what your country can do for you/);
  phase = "unsupported options";
  await assert.rejects(transcribe({ language: "de" }), error => error.status === 400);
  await assert.rejects(transcribe({ model: "whisper-1" }), error => error.status === 404);
  await assert.rejects(transcribe({ response_format: "verbose_json" }), error => error.status === 400);
  const waitFor = async predicate => {
    const deadline = Date.now() + 30000;
    while (Date.now() < deadline) {
      if (predicate(await health())) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("health transition timed out");
  };
  phase = "text transcription and busy refusal";
  const textPromise = transcribe({ response_format: "text" });
  textPromise.catch(() => {}); // Awaited below; avoid an early unhandled rejection.
  await waitFor(state => state.status === "busy");
  await assert.rejects(transcribe(), error => error.status === 429);
  assert.equal(await textPromise, json.text);

  // Abort an owned request; the model must become available and remain usable.
  phase = "disconnect cancellation";
  const controller = new AbortController();
  const aborted = transcribe({}, { signal: controller.signal }).then(() => false, () => true);
  await waitFor(state => state.status === "busy");
  controller.abort();
  assert.equal(await aborted, true);
  await waitFor(state => state.status === "ready");
  phase = "reuse after cancellation";
  assert.equal((await transcribe()).text, json.text);
  assert.equal(stdout, "", "HTTP worker must not emit transcripts or keys on stdout");
  console.log("PASS: official OpenAI client models + WAV JSON/text, authentication, Host/Origin, unsupported options, busy/no queue, disconnect cancellation and reuse");
} catch (error) {
  console.error(`REST fixture failed during: ${phase}`);
  throw error;
} finally {
  lines.close();
  if (child.exitCode === null && child.signalCode === null) child.kill("SIGINT");
  await Promise.race([exited, new Promise(resolve => { const timer = setTimeout(() => { child.kill("SIGKILL"); resolve(); }, 8000); timer.unref(); })]);
}
