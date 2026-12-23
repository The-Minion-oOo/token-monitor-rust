"""Check that idle clients cannot hold a standalone Hub while a live stream stays open."""

import argparse
import json
import os
import secrets
import socket
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.request import urlopen


def is_open(client):
    client.setblocking(False)
    try:
        return client.recv(65536) != b''
    except BlockingIOError:
        return True
    except OSError:
        return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--hub', type=Path, required=True)
    parser.add_argument('--clients', type=int, default=200)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        address = probe.getsockname()
    secret = secrets.token_urlsafe(24)
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        hub = subprocess.Popen(
            [str(args.hub.resolve()), '--bind', f'127.0.0.1:{address[1]}', '--state-dir', f'{folder}/hub'],
            env={**os.environ, 'TOKEN_MONITOR_RUST_HUB_SECRET': secret},
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    stream = socket.create_connection(address, timeout=1)
                    break
                except OSError:
                    if time.monotonic() > deadline:
                        raise
                    time.sleep(0.1)
            stream.sendall(f'GET /api/stats/stream HTTP/1.1\r\nHost: hub\r\nAuthorization: Bearer {secret}\r\n\r\n'.encode())
            reply = stream.recv(4096)
            if b' 200 ' not in reply.split(b'\r\n')[0]:
                raise SystemExit(f'The live stream did not open: {reply[:80]!r}')
            silent = [socket.create_connection(address) for _ in range(args.clients)]
            partial = socket.create_connection(address)
            partial.sendall(b'GET /api/health HTTP/1.1\r\nHost: hub\r\n')
            started, readings = time.monotonic(), []
            for wait in (5, 15, 80):
                time.sleep(max(0, started + wait - time.monotonic()))
                asked = time.perf_counter()
                with urlopen(f'http://127.0.0.1:{address[1]}/api/health', timeout=5) as health:
                    status = health.status
                health_ms = round((time.perf_counter() - asked) * 1000, 1)
                readings.append({
                    'seconds': wait, 'silentOpen': sum(map(is_open, silent)),
                    'partialOpen': is_open(partial), 'streamOpen': is_open(stream),
                    'health': status, 'healthMs': health_ms,
                })
            result = {'clients': args.clients, 'readings': readings}
        finally:
            hub.kill()
            hub.wait()
    text = json.dumps(result, indent=2) + '\n'
    if args.output:
        args.output.write_text(text, encoding='utf-8')
    print(text, end='')
    last = readings[-1]
    if readings[1]['silentOpen'] or last['partialOpen'] or not last['streamOpen']:
        raise SystemExit('Idle clients were not released, or the live stream closed')


if __name__ == '__main__':
    main()
