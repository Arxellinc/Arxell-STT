# Optional peer mode: explicit trust, no background discovery

Stage 6B starts with one manually configured peer. This is intentionally a
smaller scope than automatic pairing/discovery: no mDNS daemon, registry, DNS
resolution, certificate issuer, credential database or startup network scan.
Nothing is enabled by a normal desktop or worker launch.

## Lean build choices

```sh
# Existing local CPU worker; no added TLS dependencies:
cargo build --locked -p voice-daemon

# Inference server with optional TLS:
cargo build --locked -p voice-daemon --features lan

# Remote-only edge worker: no native inference, C++/GPU, CPAL, GTK or Tauri:
cargo build --locked -p voice-daemon --no-default-features --features lan
```

Build these separately: Cargo unifies core/backend features when the desktop
and worker are selected together. The `lan` feature adds Rustls (ring provider),
Tokio TLS and PEM parsing, using the existing Hyper HTTP client/server and
SHA-256 implementation. It does not add a second HTTP library or model runtime.
The default desktop and default worker dependency graphs contain none of these
optional TLS crates. The desktop GUI itself still uses local inference; this is
not a claim that the GUI has become a remote-only client.

## Provision and approve a peer

1. On the server, provision an unencrypted PEM private key and **one leaf PEM
   certificate**, with an IP Subject Alternative Name matching the server's
   numeric address. A self-signed, non-CA certificate works. Keep the key private
   (`0600` on Unix); group/world-readable keys are refused. Windows key ACL
   acceptance remains pending. There is no automatic key/certificate creation.
2. Generate a random server API key (32–128 URL-safe ASCII characters), and set
   it as `ARXELL_API_TOKEN` in the server process environment. Never put actual
   keys in command arguments, repository files, logs or examples.
3. Start the explicitly enabled server:

   ```sh
   voiced serve --lan PRIVATE_IP:14322 --cert /secure/server.pem --key /secure/key.pem
   ```

   Global `--model PATH`/`--backend cpu|auto|gpu` options go before `serve`.
   The same bounded REST contract and verified curated model are used.
4. Transfer the **public certificate**, API key and expected certificate SHA-256
   through a trusted out-of-band channel. Confirm the fingerprint independently
   before sending audio. Hash the DER certificate, not the PEM text. For example,
   on the trusted server:

   ```sh
   openssl x509 -in /secure/server.pem -outform DER | openssl dgst -sha256
   ```

   Supply only the 64 hexadecimal digest characters to the client flag below.
   Merely fetching a certificate from an unverified endpoint and hashing that
   same download is **not independent verification**. The software never does
   trust-on-first-use or automatically accepts a changed fingerprint.
5. On the client, set the independently supplied API key as `ARXELL_PEER_TOKEN`:

   ```sh
   voiced --peer https://PRIVATE_IP:14322 --peer-cert /trusted/server.pem \
     --peer-sha256 VERIFIED_64_HEX_DIGEST probe

   voiced --peer https://PRIVATE_IP:14322 --peer-cert /trusted/server.pem \
     --peer-sha256 VERIFIED_64_HEX_DIGEST transcribe recording.wav
   ```

The three peer flags must be supplied together, before the command. They are
public configuration, not credentials. A startup authenticated health request
checks the curated English WAV/JSON capability contract; it sends no audio.
`probe` reports the remote route/capabilities, not local GPU devices. File
transcription is batch-only and does not claim live partial text or dictation.
Remote mode never loads a local model; an absent `ARXELL_MODEL` file is fine.
Local `--model`/`--backend` options do not select or change the peer's model or
compute backend; the remote server owns those choices.

This manual certificate approval plus separately supplied bearer key is the
initial pairing mechanism. There are no short pairing codes, per-device key
registry or automatic trust persistence. Rotate/revoke the shared key by
restarting the server with a new value and explicitly updating intended peers.
Certificate renewal requires new independent fingerprint approval; expired,
wrong-name or changed certificates are rejected, not silently trusted.

## Address, trust and privacy policy

- TLS is mandatory for `--lan`, including loopback tests. `serve --http` remains
  loopback-only. There is no plaintext LAN override or insecure certificate flag.
- Bind/peer addresses must be explicit numeric IPv4 private/loopback or IPv6
  unique-local/loopback addresses; CGNAT `100.64.0.0/10` is also allowed for
  private overlays. No wildcards, public addresses, DNS names, URL credentials,
  alternate paths or query strings. No proxy environment variables are consulted.
  IPv6 link-local scope identifiers and DNS-based peers are not implemented.
- Incoming source addresses are restricted to those private/loopback ranges;
  this is an additional filter, **not** a replacement for TLS/authentication or a
  claim that all traffic from a private address is trusted. No firewall, VPN or
  router settings are changed by the application or tests.
- The client trusts only the supplied certificate and exact approved leaf
  SHA-256. Pinning **adds to** standard certificate validity, IP identity, chain
  and handshake signature validation; none is disabled. Credentials and audio
  are sent only after this handshake succeeds. There are no built-in public CA
  roots or automatic certificate rotation in peer mode.
- TLS HTTP requires the exact listener IP:port as Host and refuses all browser
  Origins. There are no permissive CORS headers. Native clients are the initial
  scope; browser-origin approval is a separate product/security decision.
- Enabling `--peer` explicitly authorizes sending requested audio to that peer.
  There is no background capture or always-listening mode, and no audio is sent
  by capability checks. No transcript history, audio spool or credentials file is
  created by this adapter. API keys are sensitive HTTP headers, not logged data.

## Routing, bounds and failures

`--peer` also works with `serve --stdio` and an authenticated **loopback** REST
gateway (`serve --http IP:port`). The gateway has its own `ARXELL_API_TOKEN`,
independent of `ARXELL_PEER_TOKEN`; all accepted transcription uploads in that
explicit mode are sent to the configured peer. It uses the existing scheduler
and batch provider contract, not a second inference pipeline. The default
desktop WebSocket API and desktop delivery are unchanged. Chained remote LAN
servers (`--peer ... serve --lan ...`) are refused.

- At most 120 seconds of normalized mono 16 kHz audio per remote batch. Input is
  encoded as float WAV without lossy quantization; multipart delimiter collisions
  are checked before sending. Existing file/upload/text limits still apply.
- One TLS connection per request, no connection pool or idle polling. Connect
  and TLS handshake each have a 5-second bound; startup health is bounded by
  15 seconds total and a 64 KiB response limit. Each transcription has a
  180-second overall request deadline and bounded JSON/text output.
- Active cancellation uses a 20 ms polling interval while a request is running;
  runtime scheduling can delay that check. It drops the connection driver,
  asking the server to cancel. This is not a hard cancellation-latency bound or a
  guarantee that remote compute instantly stopped. No idle cancellation timer
  runs when the stdio worker is waiting for a request.
- No redirects, automatic retries, DNS/proxy fallback, local fallback or
  mid-session provider switching. A failed/uncertain request may have executed
  remotely and is never silently replayed. An explicitly submitted later job is
  a new request, not recovery of the failed one.
- The local REST gateway retains Stage 6A's conservative failure policy: an
  unexpected provider failure (including a non-cancellation peer error) marks it
  unavailable until restart. A gateway and server have separate admission/model
  ownership; there is no cross-process GPU scheduling guarantee.

Discovery, live remote streaming, desktop remote-provider settings, automatic
pairing/renewal, persistent secret storage and cross-machine release acceptance
remain out of scope. Keeping those explicit avoids background services and
default dependency growth. Do not expose this service through public tunnels.

## Tests

```sh
# Uses disposable OpenSSL certificates and loopback mock-STT servers:
cargo test --locked -p voice-daemon --no-default-features --features lan

# Opt-in real-model test with separately built binaries:
python3 tests/lan-worker.py --server /path/to/lan-inference-voiced \
  --client /path/to/remote-only-voiced
```

Tests cover pin/name/expiry checks, changed certificates before HTTP credentials,
wrong keys before audio, batch contract, busy/error/redirect no replay, and
in-flight cancellation and clean gateway shutdown. Real-model acceptance uses local ephemeral TLS listeners,
JFK fixture audio and CPU inference, with a remote-only executable and a local
REST gateway. This is not evidence of a physical LAN deployment, Windows/macOS
native acceptance, throughput under load or installed packaging.
