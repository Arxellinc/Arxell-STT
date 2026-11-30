#!/usr/bin/env python3
"""Opt-in bundle acceptance with a private model copy; no microphone or typing.
Build separate inference and no-inference verifier binaries with `bundles`.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--engine', type=Path, required=True)
parser.add_argument('--verifier', type=Path, required=True)
parser.add_argument('--model', type=Path, default=ROOT / 'models/parakeet-unified-en-0.6b-Q4_K_M.gguf')
parser.add_argument('--sdk', type=Path, help='Optional separately installed OpenAI Node SDK index.mjs for full bundle-backed REST acceptance')
args = parser.parse_args()
engine, verifier = str(args.engine.resolve()), str(args.verifier.resolve())
fixture = ROOT / 'tests/fixtures/jfk.wav'
template = json.loads((ROOT / 'docs/examples/parakeet.voicepack/manifest.json').read_text())
env = dict(os.environ, ARXELL_MODEL='/deliberately/absent/model.gguf')

def run(binary, command, ok=True):
    result = subprocess.run([binary, *command], cwd=ROOT, env=env, text=True, capture_output=True, timeout=240)
    assert (result.returncode == 0) == ok, result.stderr
    return result

with tempfile.TemporaryDirectory(prefix='arxell-bundle-native-', dir='/tmp/opencode' if Path('/tmp/opencode').is_dir() else None) as directory:
    root = Path(directory)
    weights = root / 'weights'
    weights.mkdir(mode=0o700)
    model = weights / 'model.gguf'
    # Never chmod or corrupt a hard link to the user's existing model. This
    # private copy is the only weight file modified by the test.
    shutil.copyfile(args.model.resolve(), model)
    model.chmod(0o600)
    template['files'][0]['path'] = 'weights/model.gguf'
    manifest = root / 'manifest.json'
    def write(value):
        manifest.write_text(json.dumps(value))
        manifest.chmod(0o600)
    write(template)
    report = json.loads(run(verifier, ['verify-bundle', str(root)]).stdout)
    assert report['status'] == 'verified' and not report['transcribe_backend_compiled'] and not report['model_loaded'], report
    assert report['manifest']['id'] == template['id'], report
    text = run(engine, ['--bundle', str(root), '--backend', 'cpu', 'transcribe', str(fixture)]).stdout.strip()
    assert 'ask not what your country can do for you' in text.lower(), text
    if args.sdk:
        subprocess.run(['node', str(ROOT / 'tests/rest-client.mjs'), '--binary', engine,
                        '--bundle', str(root), '--sdk', str(args.sdk.resolve())],
                       cwd=ROOT, env=env, check=True, timeout=300)
    assert 'transcribe feature' in run(verifier, ['--bundle', str(root), 'transcribe', str(fixture)], ok=False).stderr

    # A valid legacy fallback is now available. Invalid bundles must still fail
    # instead of silently ignoring the explicitly selected bundle.
    env['ARXELL_MODEL'] = str(args.model.resolve())

    bad = json.loads(json.dumps(template))
    bad['pipeline'] = 'unimplemented-onnx'
    write(bad)
    result = run(engine, ['--bundle', str(root), 'transcribe', str(fixture)], ok=False)
    assert 'unsupported' in result.stderr and 'weights memory-mapped' not in result.stderr, result.stderr
    bad = json.loads(json.dumps(template))
    bad['files'][0]['path'] = '../outside.gguf'
    write(bad)
    run(verifier, ['verify-bundle', str(root)], ok=False)
    write(template)

    # Same-size corruption must fail the actual approved-artifact checksum,
    # not merely pass a manifest-provided digest or size-only cache.
    with model.open('r+b') as file:
        first = file.read(1)
        file.seek(0)
        file.write(bytes([first[0] ^ 0xff]))
    result = run(verifier, ['verify-bundle', str(root)], ok=False)
    assert 'SHA-256 mismatch' in result.stderr, result.stderr
    result = run(engine, ['--bundle', str(root), 'transcribe', str(fixture)], ok=False)
    assert 'SHA-256 mismatch' in result.stderr and 'weights memory-mapped' not in result.stderr, result.stderr
    print('PASS: offline no-inference verification, real bundled CPU transcription, unsupported pipeline/traversal/corruption refusal; original model untouched')
