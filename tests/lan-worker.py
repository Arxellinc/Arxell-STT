#!/usr/bin/env python3
"""Opt-in local TLS/remote-only worker acceptance. No actual LAN exposure.
Requires OpenSSL, a native LAN-enabled server binary, a remote-only client binary
and the curated local model. All listeners use ephemeral loopback ports.
"""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import queue
import re
import secrets
import signal
import ssl
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--server', type=Path, required=True)
parser.add_argument('--client', type=Path, required=True)
parser.add_argument('--model', type=Path, default=ROOT / 'models/parakeet-unified-en-0.6b-Q4_K_M.gguf')
args = parser.parse_args()
server_binary, client_binary = str(args.server.resolve()), str(args.client.resolve())
processes = []

def start(command, env, scheme):
    process = subprocess.Popen(command, cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    processes.append(process)
    lines = queue.Queue()
    def drain():
        for line in process.stderr:
            lines.put(line)
        lines.put(None)
    threading.Thread(target=drain, daemon=True).start()
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        line = lines.get(timeout=max(.1, deadline - time.monotonic()))
        assert line is not None, 'owned worker exited before listening'
        match = re.search(r'authenticated HTTP listening on (' + scheme + r'://127\.0\.0\.1:\d+)', line)
        if match:
            return process, match[1]
    raise AssertionError('owned worker startup timed out')

with tempfile.TemporaryDirectory(prefix='arxell-lan-', dir='/tmp/opencode' if Path('/tmp/opencode').is_dir() else None) as directory:
    work = Path(directory)
    cert, key = work / 'certificate.pem', work / 'private.pem'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes',
                    '-subj', '/CN=Arxell disposable acceptance', '-addext', 'subjectAltName=IP:127.0.0.1',
                    '-addext', 'basicConstraints=critical,CA:FALSE', '-days', '1', '-out', str(cert), '-keyout', str(key)],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True, timeout=10)
    pin = hashlib.sha256(ssl.PEM_cert_to_DER_cert(cert.read_text())).hexdigest()
    remote_key, local_key = secrets.token_urlsafe(32), secrets.token_urlsafe(32)
    try:
        server, address = start([server_binary, '--model', str(args.model.resolve()), '--backend', 'cpu', 'serve', '--lan',
                                 '127.0.0.1:0', '--cert', str(cert), '--key', str(key)],
                                dict(os.environ, ARXELL_API_TOKEN=remote_key), 'https')
        peer_args = ['--peer', address, '--peer-cert', str(cert), '--peer-sha256', pin]
        env = dict(os.environ, ARXELL_PEER_TOKEN=remote_key, ARXELL_API_TOKEN=local_key,
                   ARXELL_MODEL=str(work / 'deliberately-absent-local-model.gguf'))
        def client(command, extra_env=None, ok=True, extra_peer=None):
            result = subprocess.run([client_binary, *(extra_peer or peer_args), *command], cwd=ROOT,
                                    env=extra_env or env, text=True, capture_output=True, timeout=220)
            assert (result.returncode == 0) == ok, 'remote-only client exit status unexpected: ' + result.stderr
            return result
        probe = json.loads(client(['probe']).stdout)
        assert probe['provider']['backend'] == 'remote-tls' and not probe['capabilities']['streaming'], probe
        text = client(['transcribe', str(ROOT / 'tests/fixtures/jfk.wav')]).stdout.strip()
        assert 'ask not what your country can do for you' in text.lower(), text
        client(['probe'], dict(env, ARXELL_PEER_TOKEN=secrets.token_urlsafe(32)), ok=False)
        client(['probe'], ok=False, extra_peer=['--peer', address, '--peer-cert', str(cert), '--peer-sha256', '0' * 64])
        client(['probe'], ok=False, extra_peer=['--peer', address.replace('https:', 'http:'), '--peer-cert', str(cert), '--peer-sha256', pin])

        # The remote-only executable can also route an authenticated loopback
        # REST request. This exercises the synchronous adapter inside a blocking
        # HTTP worker, without a second native model/runtime on the edge.
        gateway, gateway_address = start([client_binary, *peer_args, 'serve', '--http', '127.0.0.1:0'], env, 'http')
        boundary = 'arxell-test-gateway'
        body = (f'--{boundary}\r\nContent-Disposition: form-data; name="model"\r\n\r\nparakeet-unified-en-0.6b\r\n'
                f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="fixture.wav"\r\nContent-Type: audio/wav\r\n\r\n').encode()
        body += (ROOT / 'tests/fixtures/jfk.wav').read_bytes() + f'\r\n--{boundary}--\r\n'.encode()
        request = urllib.request.Request(gateway_address + '/v1/audio/transcriptions', data=body,
                                        headers={'Authorization': 'Bearer ' + local_key, 'Content-Type': 'multipart/form-data; boundary=' + boundary})
        with urllib.request.urlopen(request, timeout=220) as response:
            assert json.load(response)['text'] == text

        context = ssl.create_default_context(cafile=str(cert))
        request = urllib.request.Request(address + '/health', headers={'Authorization': 'Bearer ' + remote_key})
        with urllib.request.urlopen(request, context=context, timeout=10) as response:
            assert json.load(response)['status'] == 'ready'
        try:
            urllib.request.urlopen(address.replace('https:', 'http:') + '/health', timeout=10)
        except urllib.error.HTTPError:
            raise AssertionError('TLS listener answered plaintext with an HTTP status') from None
        except (OSError, urllib.error.URLError, http.client.HTTPException):
            pass
        else:
            raise AssertionError('TLS listener accepted plaintext HTTP')
        print('PASS: real CPU TLS server, remote-only file transcription and authenticated local gateway; wrong key/pin/plaintext refused; no local model needed')
    finally:
        for process in reversed(processes):
            if process.poll() is None:
                process.send_signal(signal.SIGINT)
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
            assert process.returncode == 0, 'owned HTTP worker did not shut down cleanly'
            assert process.stdout.read() == '', 'HTTP worker wrote unexpected stdout'
