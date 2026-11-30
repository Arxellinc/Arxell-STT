#!/usr/bin/env python3
"""Check selected dependency graphs without compiling desktop/native libraries.
Separate cargo invocations intentionally avoid workspace feature unification.
"""
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent.parent
TLS = {'rustls', 'tokio-rustls', 'ring', 'rustls-pemfile'}
NATIVE_STT_GUI_CAPTURE = {'transcribe-cpp', 'transcribe-cpp-sys', 'cpal', 'gtk', 'glib',
                          'tauri', 'tauri-runtime', 'webkit2gtk', 'ort', 'ort-sys'}
PROFILES = (
    ('default desktop', ['-p', 'arxell-speak'], TLS),
    ('default worker', ['-p', 'voice-daemon'], TLS),
    ('remote-only worker', ['-p', 'voice-daemon', '--no-default-features', '--features', 'lan'], NATIVE_STT_GUI_CAPTURE),
    ('offline bundle verifier', ['-p', 'voice-daemon', '--no-default-features', '--features', 'bundles'], NATIVE_STT_GUI_CAPTURE | TLS),
)
for label, selection, forbidden in PROFILES:
    output = subprocess.check_output(['cargo', 'tree', '--locked', *selection,
                                      '--edges', 'normal', '--prefix', 'none'], cwd=ROOT, text=True)
    packages = {line.split()[0] for line in output.splitlines() if line.strip()}
    unexpected = packages & forbidden
    if unexpected:
        raise SystemExit(f'{label}: unexpected default dependencies: {sorted(unexpected)}')
    if label.startswith('default'):
        features = subprocess.check_output(['cargo', 'tree', '--locked', *selection,
                                           '--edges', 'features', '--invert', 'voice-core'], cwd=ROOT, text=True)
        if 'voice-core feature "bundles"' in features:
            raise SystemExit(f'{label}: optional bundle feature became a default')
    print(f'PASS: {label} dependency boundary')
