# Loopback transcription REST (Stage 6A)

`voiced` exposes a deliberately limited OpenAI-compatible transcription contract.
It does not contact OpenAI or any cloud provider. Only an explicit HTTP command
opens a listener; GUI launch, CLI transcription and stdio mode do not enable REST.

## Start

```sh
cargo build --locked -p voice-daemon
# Generate a fresh local key; do not commit it, print it or put it in CLI arguments.
export ARXELL_API_TOKEN="$(node -e 'process.stdout.write(require("node:crypto").randomBytes(32).toString("hex"))')"
target/debug/voiced serve --http 127.0.0.1:14322
```

Global `--model PATH` and `--backend cpu|auto|gpu` options precede `serve`.
`ARXELL_MODEL` is also supported. The curated model must already be present;
its existing size and SHA-256 are verified before serving. CPU-only is the
default build/backend; explicit Vulkan/Metal builds remain available.

Numeric IPv4/IPv6 loopback addresses only; `[::1]:14322` is valid and port `0`
selects an unused port (reported on stderr). Wildcards, hostnames and LAN binds
are refused. The standalone default port differs from the desktop WebSocket
port, so neither replaces or silently redirects the other. Each process loads
its own model; they do not share admission or GPU memory.

The API key is required even on loopback: 32–128 ASCII letters, digits, `_` or
`-`. Use a cryptographically random value. No key is generated into a repository
file or logged by the server. Environment variables are not a credential vault;
same-user processes may be able to inspect them. Ctrl+C stops accepting requests
and cancels active HTTP inference. No background service is installed.

## Supported contract

All routes require `Authorization: Bearer <key>`.

| Route | Response |
| --- | --- |
| `GET /health` | Readiness/busy/unavailable status, actual backend/device, capabilities and limits |
| `GET /v1/models` | OpenAI-style list containing the single verified, loaded model |
| `POST /v1/audio/transcriptions` | Multipart upload returning JSON `{ "text": "..." }` or plain text |

Multipart parameters:

- **`file`** (required): actual RIFF/WAV bytes, not a server path or URL. Filename
  and MIME type never choose a decoder or filesystem destination. Audio is held
  in memory, not written to a temporary recording file.
- **`model`** (required): `parakeet-unified-en-0.6b`, also returned by `/v1/models`.
  There is no misleading `whisper-1` alias.
- **`response_format`**: `json` (default) or `text`.
- **`language`**: omitted or `en`; the curated model is English-only.
- **`temperature`**: omitted or `0`.
- Empty `prompt` and `stream=false` are tolerated as no-ops. Nonempty prompts,
  REST streaming, timestamps, other formats/languages and unknown or duplicate
  parameters are rejected rather than ignored or fabricated.

WAV supports 8–192 kHz, 1–8 channels, integer PCM or 32-bit float. Input is
checked, mixed to mono and resampled through the extracted desktop processor.
Nonfinite/out-of-range input samples are refused; resampling overshoot is clamped.
MP3, FLAC, Ogg/Opus, WebM, raw PCM, translations and TTS are **not implemented**.
This is a subset contract, not a claim of complete OpenAI Audio API support.

## Client example

Using the official OpenAI Node SDK (installed separately):

```js
import OpenAI from "openai";
import { createReadStream } from "node:fs";

const client = new OpenAI({
  baseURL: "http://127.0.0.1:14322/v1",
  apiKey: process.env.ARXELL_API_TOKEN,
  maxRetries: 0, // Never silently replay an uncertain audio request.
  timeout: 200_000,
});
const models = await client.models.list();
const transcript = await client.audio.transcriptions.create({
  model: models.data[0].id,
  file: createReadStream("recording.wav"),
  language: "en",
  response_format: "json",
});
console.log(transcript.text);
```

The server never replays requests or switches providers mid-request. SDKs may
retry by default, so explicitly disable client retries. Client disconnect/abort
requests native cancellation, and admission stays held until that worker exits.
Cancellation is cooperative, not a universal hard-stop guarantee.

## Security and resource limits

- 8 simultaneous HTTP connections maximum; excess connections are closed.
  HTTP/1 only, no keep-alive, 32 headers/16 KiB parser buffer, 5-second header
  deadline and 220-second total connection deadline.
- One transcription upload/decode/inference at a time. Busy requests receive
  `429` with `Retry-After`; there is no application waiting queue.
- Total multipart body at most 25 MiB, at most 8 unique fields, 1–32-byte names
  and 1024-byte parameter values; 30-second upload deadline.
- At most 120 seconds of audio, 180-second cooperative inference deadline,
  185-second decode/inference response wait, and 2 MiB final transcript limit.
  Initial model verification/loading happens before listening and outside those
  request deadlines. A noncooperative worker retains admission rather than being
  overlapped by another job.
- Missing/wrong keys return `401`; authentication precedes body extraction.
  Constant-time comparison is used for equal-length keys. `Host` must name a
  numeric loopback address or `localhost`, with the listener's actual port.
  `Origin`, if present, must be an allowed same-port loopback HTTP authority.
  There are no permissive CORS headers. Browser/Tauri workflows from other
  origins need an explicit future trust policy, not an automatic allowlist.
- Application errors use `{ "error": { "message", "type", "param", "code" } }`.
  Invalid parameters/audio return `400`, unknown models `404`, oversized bodies
  `413`, unsupported codecs `415`, upload timeout `408`, and inference timeout
  `504`. Native errors are sanitized. An unexpected inference failure marks the
  model unavailable (`503` health/further transcription) until restart.
- Responses use `Cache-Control: no-store`. No transcript history, request audio,
  API key, or response text is intentionally logged by the HTTP adapter. Native
  engine/backend diagnostics still go to stderr.

Do not expose the plaintext listener using a proxy or tunnel. Optional pinned
TLS and explicit peer routing are documented in [LAN.md](./LAN.md); they require
a separate `lan` feature build and explicit commands. Discovery remains deferred.
Neither API mode nor its tests grant desktop-input capability.

## Verification

```sh
cargo test --locked -p voice-core -p voice-daemon --no-default-features
cargo test --locked -p voice-core -p voice-daemon

# Opt-in real-model test; requires Node and a separately installed OpenAI SDK:
node tests/rest-client.mjs --binary target/debug/voiced \
  --sdk /path/to/openai/index.mjs
```

The native contract test was run with OpenAI Node SDK **7.65.0**, using the JFK
fixture on local CPU inference. It covers real multipart JSON/text, model
listing, auth/Host/Origin failures, unsupported options, busy refusal, client
abort and successful subsequent reuse. No cloud request or user microphone is
involved. This does **not** establish OpenCode or another application's complete
voice-workflow compatibility, nor Windows/macOS installed acceptance.
