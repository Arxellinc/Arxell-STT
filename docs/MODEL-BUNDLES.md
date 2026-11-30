# Optional verified model bundles (Stage 7A)

Bundles are directories with a bounded `manifest.json` plus the model artifact.
This increment adds metadata, offline verification and real loading for the
already approved Parakeet GGUF model—not an inference runtime or an installer.

## Lean build and commands

```sh
# Metadata/hash verification without native inference, capture, GUI or TLS:
cargo build --locked -p voice-daemon --no-default-features --features bundles
target/debug/voiced verify-bundle /path/to/parakeet.voicepack

# Actual CPU inference, with the existing backend:
cargo build --locked -p voice-daemon --features bundles
target/debug/voiced --bundle /path/to/parakeet.voicepack transcribe recording.wav
target/debug/voiced --bundle /path/to/parakeet.voicepack serve --stdio
target/debug/voiced --bundle /path/to/parakeet.voicepack serve --http 127.0.0.1:14322
```

HTTP still requires `ARXELL_API_TOKEN`. Platform GPU features and optional `lan`
can be explicitly combined with `bundles`; the existing backend/TLS policies
remain unchanged. Use separate build invocations to avoid workspace feature
unification when checking a no-inference verifier.

`verify-bundle` reads and hashes files only: it does not initialize a model or
backend, request device permissions, download files, open a listener, or contact
a peer. Its JSON report contains `status`, the checked manifest,
`transcribe_backend_compiled`, and `model_loaded:false`. That compile-time flag
is **not** a hardware probe, model-load result or accuracy benchmark.

`--bundle` is an explicit local model selection, before an inference command.
It cannot be combined with `--model`, `--peer`, `probe` or `verify-bundle`.
An inherited `ARXELL_MODEL` does not override it. An invalid bundle fails; there
is no fallback to a legacy file, another model, or a remote provider. Existing
`--model` paths and the desktop's model selection/download behavior are unchanged.
The desktop UI does not yet install or select bundle directories.

The feature is off by default in both crates. `voice-core/bundles` uses existing
Serde/SHA-256 and optional `serde_json`, already used by the worker. It adds no
new resolved package or model runtime. No scanning, watcher, registry, cache,
credential store, archive extraction or automatic installation was added.

## Format version 1

Use [the checked example](examples/parakeet.voicepack/manifest.json) as the exact
schema. A minimal layout is:

```text
parakeet.voicepack/
  manifest.json
  model.gguf
```

The model is **not included** in the example or installers. Stage 7A accepts:

- `schema_version: 1` and the canonical model ID `parakeet-unified-en-0.6b`;
- pipeline `transcribe-cpp/parakeet-buffered`;
- mono 16 kHz, `languages:["en"]`, model batch and native streaming capabilities;
- exactly one `model` artifact with a relative path, exact byte size and SHA-256.

These capabilities describe the existing model/adapter, **not** new transports:
REST and peer mode remain batch-only. HTTP models/health and the manifest share
the core's canonical ID, so a bundle cannot relabel a different model as Parakeet.

The declared size and digest must also match the application's existing curated
approval (477,274,496 bytes; digest in the example). Then the actual file is
hashed. Editing a manifest to match arbitrary weights does not approve them.
Unknown versions, pipelines, IDs, languages, capability changes, missing/unknown
fields, duplicate JSON fields and additional artifact roles are rejected.

This is intentionally one validated family, not a universal pack format for
ONNX/TTS/wake word. Additional families require their own real adapter, approved
assets, DSP/decoder/capability checks, native evidence and licence review.
No new redistribution licence is granted by a manifest; preserve upstream model
licences/notices before distributing any weights. Unlisted README/licence files
are not interpreted or executed; only declared artifacts are verified/loaded.

## Path and integrity policy

- Manifest size at most 64 KiB. Artifact paths at most 512 UTF-8 bytes with
  components at most 128 bytes, using `/` separators.
- No absolute, empty, `.`/`..`, backslash, drive/ADS, control-character, wildcard
  or common Windows device/ambiguous-name paths. Leading/trailing whitespace and
  trailing dots are refused. Relative Unicode names are allowed otherwise.
- Inspect each member component; refuse symlinks, nonregular files and Windows
  reparse points/junctions. The root's final symlink is also refused, including
  trailing `/` or `/.` aliases. The resolved artifact must remain under the
  canonical root. Operator-selected parent directories remain a trust assumption.
- On Unix, the root, manifest, artifact and artifact subdirectories must not be
  group/world writable. Recommended staging permissions are `0700` directories
  and `0600` files (public read-only distributions may use `0755`/`0644`). This is
  intentionally stricter than legacy file selection; no existing file is chmodded
  or migrated automatically. If making a private copy, adjust only that copy.
  **Do not chmod a hard link** to a shared model expecting the original to remain
  unchanged—permissions belong to the shared inode.
- Check the opened file's actual length; stream the digest through a 64 KiB
  buffer, bounded by the approved size plus one byte. Detect truncated/growing
  files and ordinary size/mtime changes during the read. Same-size edits fail
  even if their original mtime is restored: there is no size/mtime-only cache.
- Each load verifies the bundle once before calling the existing native loader.
  An earlier offline report is not a reusable authorization or a cache token.
  Hashes are not skipped, and the verifier does not copy the whole model into
  an additional RAM blob. Native backend memory behavior is unchanged. Explicitly
  verifying and later loading are two separate verification runs.

**Filesystem limitation:** this is not a hostile-filesystem sandbox or an atomic
snapshot. The upstream native loader reopens a path and can memory-map weights,
just as with legacy verified loading. Do not modify/replace bundles concurrently
with verification, loading or inference. Use a controlled, stable filesystem and
trusted parent directories; checks cannot defeat an adversary racing path or
file changes. Windows reparse/ACL behavior, network filesystems, power loss and
installed cross-platform operation still need native acceptance.

## Verification

```sh
cargo test --locked -p voice-core -p voice-daemon --no-default-features \
  --features voice-daemon/bundles
cargo test --locked -p voice-core -p voice-daemon --features voice-daemon/bundles

# Opt-in real-weight test with separately built binaries:
python3 tests/bundle-worker.py --engine /path/to/inference-voiced \
  --verifier /path/to/no-inference-voiced
```

Tests cover contract/pin refusal, malformed/ambiguous JSON, bounded manifests,
traversal/device/ADS names, symlinks including root aliases, Unix permissions,
nonregular members, and actual hashing despite preserved size/mtime. The native
fixture uses a private copy of the approved model to check offline verification,
real CPU transcription, unsupported pipeline/traversal refusal, same-size weight
corruption, and no fallback even when a valid legacy model is available.
It does not change the original model's contents or permissions.
