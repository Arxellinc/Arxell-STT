#!/usr/bin/env python3
"""Explicit opt-in native fixture test. No microphone, GUI, sockets or typing.
Build first: cargo build --locked -p voice-daemon
Run: python3 tests/headless-worker.py --binary target/debug/voiced
"""
import argparse
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--model', type=Path, default=ROOT / 'models/parakeet-unified-en-0.6b-Q4_K_M.gguf')
args = parser.parse_args()
binary = args.binary.resolve()
model = args.model.resolve()
fixture = ROOT / 'tests/fixtures/jfk.wav'
prefix = [str(binary), '--model', str(model), '--backend', 'cpu']

def run(command, data=None):
    result = subprocess.run(prefix + command, input=data, text=True,
                            capture_output=True, cwd=ROOT, timeout=240)
    assert result.returncode == 0, result.stderr
    return result

probe = json.loads(run(['probe']).stdout)
assert any(item['name'] == 'Cpu' and item['available'] for item in probe['backends']), probe
batch = run(['transcribe', str(fixture)]).stdout.strip()
assert 'ask not what your country can do for you' in batch.lower(), batch
records = [
    'not json',
    json.dumps({'id': 1, 'file': str(fixture)}),
    json.dumps({'id': 2, 'file': str(ROOT / 'tests/fixtures/does-not-exist.wav')}),
    json.dumps({'id': 3, 'file': str(fixture), 'unexpected': True}),
    json.dumps({'id': 4, 'file': str(fixture)}),
]
result = run(['serve', '--stdio'], '\n'.join(records) + '\n')
responses = [json.loads(line) for line in result.stdout.splitlines()]
assert len(responses) == 5, responses
assert responses[0]['id'] is None and 'error' in responses[0], responses
assert responses[1] == {'id': 1, 'text': batch}, responses[1]
assert responses[2]['id'] == 2 and 'error' in responses[2], responses[2]
assert responses[3]['id'] is None and 'error' in responses[3], responses[3]
assert responses[4] == {'id': 4, 'text': batch}, responses[4]

# Oversized input must stop without decoding/reinterpreting trailing input.
oversized = subprocess.run(prefix + ['serve', '--stdio'], input='x' * (16 * 1024 + 1),
                           text=True, capture_output=True, cwd=ROOT, timeout=60)
assert oversized.returncode != 0 and not oversized.stdout, oversized.stdout
assert 'exceeded 16 KiB' in oversized.stderr, oversized.stderr
print('PASS: CPU probe, fixture transcription, repeated stdio requests, malformed/missing/oversized refusal; stdout is protocol-only')
