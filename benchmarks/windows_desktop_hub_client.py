"""Replay a Windows desktop receiver against Rust and Javis loopback Hubs."""

import argparse
from contextlib import contextmanager, suppress
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
from queue import Empty
import secrets
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

import psutil

from windows_activity import run_app
from windows_baseline import (
    RenderEvents, claude_turn, iso, json_lines, port_for_run, repeat_until,
    roots_and_settings, send_command, write_fixture,
)


JAVIS_HUB = """
const path = require('node:path');
const [reference, port, state, total] = process.argv.slice(1);
const { createHub } = require(path.join(reference, 'src/hub/server.js'));
const hub = createHub({
    port: Number(port), host: '127.0.0.1', secret: process.env.TOKEN_MONITOR_SECRET,
    dataFile: state
});
hub.ingest({
    deviceId: 'desktop-client-fixture', name: 'Desktop client fixture',
    updatedAt: new Date().toISOString(),
    today: { totalTokens: Number(total), clients: { codex: Number(total) } }
});
hub.start().catch(error => { console.error(error); process.exitCode = 1; });
"""


def command(exe, scanner, port):
    return [str(exe), '--benchmark', '--scanner', str(scanner),
            '--hub', '--hub-bind', f'127.0.0.1:{port}']


def request(port, path, secret, payload=None):
    headers = {'Authorization': f'Bearer {secret}'}
    body = None
    if payload is not None:
        headers['Content-Type'] = 'application/json'
        body = json.dumps(payload).encode('utf-8')
    with urlopen(Request(f'http://127.0.0.1:{port}{path}', data=body, headers=headers),
                 timeout=3) as response:
        return json.load(response)


def today(port, secret):
    try:
        stats = request(port, '/api/stats', secret)
        return ((stats.get('periods') or {}).get('today') or {}).get('totalTokens')
    except (HTTPError, URLError, TimeoutError):
        return None


def ready(port, secret, expected, name, process):
    def read():
        total = today(port, secret)
        return total if total == expected else None
    return repeat_until(read, f'{name} Today {expected}', process, timeout=30)


@contextmanager
def host(argv, cwd, env):
    with (cwd / 'hub.log').open('wb') as log:
        with subprocess.Popen(argv, cwd=cwd, env=env, stdout=log, stderr=log,
                              stdin=subprocess.DEVNULL) as process:
            try:
                yield process
            finally:
                with suppress(psutil.NoSuchProcess):
                    children = psutil.Process(process.pid).children(recursive=True)
                    for child in reversed(children):
                        with suppress(psutil.NoSuchProcess):
                            child.terminate()
                if process.poll() is None:
                    process.terminate()


def wait_state(events, after, status, today_value, devices):
    deadline = time.perf_counter() + 40
    last = None
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        received, event = item
        if received >= after and event['event'] == 'hubclient':
            last = event
            if (event['status'], event['today'], event['devices']) == (status, today_value, devices):
                return round((received - after) * 1000, 1)
    raise TimeoutError(f'Expected {status}, Today {today_value}, devices {devices}. Last event {last}')


def replay(client, events, port, secret, hubs, advance, disconnected, local_unchanged, totals):
    initial, live, recovered, resumed = totals
    url = f'http://127.0.0.1:{port}'
    with hubs(initial):
        start = time.perf_counter()
        send_command(client, f'connect-hub {url} {secret}')
        first_ms = wait_state(events, start, 'connected', initial, 1)
        start = time.perf_counter()
        advance(live)
        live_ms = wait_state(events, start, 'connected', live, 1)
        local_unchanged()
        start = time.perf_counter()
    wait_state(events, start, 'reconnecting', live, 1)

    start = time.perf_counter()
    disconnected()
    with hubs(recovered):
        recovery_ms = wait_state(events, start, 'connected', recovered, 1)
        start = time.perf_counter()
        advance(resumed)
        resumed_ms = wait_state(events, start, 'connected', resumed, 1)
        local_unchanged()
        start = time.perf_counter()
        send_command(client, 'disconnect-hub')
        wait_state(events, start, 'disconnected', None, None)
        start = time.perf_counter()
        send_command(client, f'connect-hub {url} {secrets.token_urlsafe(24)}')
        wait_state(events, start, 'unauthorized', None, None)

    return {'initial_today': initial, 'live_today': live, 'recovered_today': recovered,
            'resumed_today': resumed, 'connect_ms': first_ms, 'live_ms': live_ms,
            'restart_recovery_ms': recovery_ms, 'resumed_ms': resumed_ms,
            'disconnect_cleared': True, 'wrong_secret_rejected': True}


def rust_replay(args, client, events, root, local_unchanged):
    _, env = roots_and_settings(root)
    _, log, session, total = write_fixture(root, 'small')
    assert total == 350
    port, secret = port_for_run(), secrets.token_urlsafe(24)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret

    def next_turn(turn):
        json_lines(log, [claude_turn(datetime.now().astimezone(), session, turn)], 'a')

    @contextmanager
    def hub(expected):
        with host(command(args.exe, args.scanner, port), root, env) as process:
            ready(port, secret, expected, 'Rust Hub', process)
            yield

    return replay(client, events, port, secret, hub, lambda count: next_turn(1 + (count - 350) // 210),
                  lambda: next_turn(3), local_unchanged, (350, 560, 770, 980))


def javis_replay(args, client, events, root, local_unchanged):
    root.mkdir()
    port, secret = port_for_run(), secrets.token_urlsafe(24)
    env = dict(os.environ, TOKEN_MONITOR_SECRET=secret)
    node = ['node', '-e', JAVIS_HUB, str(args.reference), str(port), str(root / 'devices.json')]

    def ingest(total):
        stamp = iso(datetime.now().astimezone())
        request(port, '/api/ingest', secret, {
            'deviceId': 'desktop-client-fixture',
            'name': 'Desktop client fixture',
            'updatedAt': stamp,
            'today': {'totalTokens': total, 'clients': {'codex': total}},
        })

    @contextmanager
    def hub(initial):
        with host([*node, str(initial)], root, env) as process:
            ready(port, secret, initial, 'Javis Hub', process)
            yield

    return replay(client, events, port, secret, hub, ingest, lambda: None,
                  local_unchanged, (100, 210, 390, 450))


def run(args, root):
    client_root = root / 'client'
    _, env = roots_and_settings(client_root)
    write_fixture(client_root, 'small')
    port, secret = port_for_run(), secrets.token_urlsafe(24)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret

    def local_unchanged():
        assert today(port, secret) == 350

    def collect(process):
        events = RenderEvents(process)
        ready(port, secret, 350, 'client local Hub', process)
        rust = rust_replay(args, process, events, root / 'rust-host', local_unchanged)
        javis = javis_replay(args, process, events, root / 'javis-host', local_unchanged)
        send_command(process, 'quit')
        assert process.wait(timeout=15) == 0
        return {'rust_hub': rust, 'javis_node_hub': javis, 'local_hub_today': 350}

    return run_app(client_root, env, command(args.exe, args.scanner, port), collect, True)


def sha(path):
    with path.open('rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True, help='Javis v0.108.0 source archive')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    args.exe = args.exe.resolve(strict=True)
    args.scanner = args.scanner.resolve(strict=True)
    args.reference = args.reference.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-windows-receiver-') as directory:
        report = run(args, Path(directory))
    report['windows_build'] = platform.version()
    report['app_exe_sha256'] = sha(args.exe)
    report['scanner_sha256'] = sha(args.scanner)
    report['reference_server_sha256'] = sha(args.reference / 'src/hub/server.js')
    args.output.write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(report, indent=2))


if __name__ == '__main__':
    main()
