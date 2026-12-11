"""Measure one Windows Hub run against isolated, synthetic local usage logs."""

import argparse
from contextlib import suppress
from datetime import datetime
import json
from pathlib import Path
import secrets
import statistics
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request

import jsonpatch
import psutil

from windows_baseline import (
    HTTP, ProcessSamples, claude_turn, json_lines, port_for_run, roots_and_settings,
    write_fixture,
)


def subscribe(request, process):
    deadline = time.monotonic() + 75
    while process.poll() is None and time.monotonic() < deadline:
        try:
            return HTTP.open(request, timeout=60)
        except HTTPError as error:
            if error.code != 503:
                raise
            error.close()
        except URLError:
            pass
        time.sleep(0.2)
    raise RuntimeError(f'Hub startup failed (exit {process.poll()})')


def receive_total(response, expected, state):
    size = 0
    deadline = time.monotonic() + 90
    data = []
    name = None
    while time.monotonic() < deadline:
        line = response.readline()
        if not line:
            raise EOFError('Hub stream closed')
        size += len(line)
        if line.startswith(b'event:'):
            name = line[6:].strip().decode('ascii')
        elif line.startswith(b'data:'):
            data.append(line[5:].strip())
        elif not line.strip() and data:
            event = json.loads(b'\n'.join(data))
            data.clear()
            kind = event.get('type')
            if not state and (name != 'snapshot' or kind != 'stats'):
                raise ValueError('Subscription did not begin with a complete snapshot')
            if name in ('snapshot', 'stats') and kind == 'stats':
                state.update(stats=event['stats'], revision=event.get('revision'))
            elif kind in ('delta', 'freshness'):
                base = event.get('baseRevision')
                if (type(base) is not int or base != state.get('revision')
                        or event.get('revision') != base + 1):
                    raise ValueError('Stream revision gap')
                if kind == 'delta':
                    state['stats'] = jsonpatch.apply_patch(state['stats'], event['patch'])
                state['revision'] = event['revision']
            name = None
            total = state.get('stats', {}).get('periods', {}).get('today', {}).get('totalTokens')
            if total == expected:
                return size
    raise TimeoutError(f'No SSE frame contained expected Today total {expected}')


def measure(engine, exe, scanner, root):
    profile, env = roots_and_settings(root)
    _, claude, session, total = write_fixture(root, 'small')
    port = port_for_run()
    secret = secrets.token_urlsafe(32)
    if engine == 'electron':
        path = profile / 'settings.json'
        settings = json.loads(path.read_text(encoding='utf-8'))
        settings.update(hubMode='host', hubHostPort=port, hubHostSecret=secret)
        path.write_text(json.dumps(settings), encoding='utf-8')
        command = [exe, f'--user-data-dir={profile}', '--no-first-run']
    else:
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        command = [exe, '--benchmark', '--scanner', scanner, '--hub', '--hub-bind', f'127.0.0.1:{port}']
    request = Request(f'http://127.0.0.1:{port}/api/stats/stream', headers={
        'Authorization': f'Bearer {secret}', 'Accept': 'text/event-stream', 'x-token-monitor-stream': '4',
    })
    with (root / 'app.log').open('wb') as log:
        process = subprocess.Popen(command, cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    sampler = ProcessSamples(process.pid)
    try:
        with subscribe(request, process) as stream:
            receive_total(stream, total, {})
        time.sleep(15)
        start = time.perf_counter()
        with subscribe(request, process) as stream:
            state = {}
            initial_bytes = receive_total(stream, total, state)
            latency = []
            sizes = []
            for turn in range(2, 5):
                time.sleep(2)
                then = time.perf_counter()
                json_lines(claude, [claude_turn(datetime.now().astimezone(), session, turn)], 'a')
                total += 210
                sizes.append(receive_total(stream, total, state))
                latency.append(round((time.perf_counter() - then) * 1000, 1))
        with subscribe(request, process) as stream:
            reconnect_bytes = receive_total(stream, total, {})
        end = time.perf_counter()
        samples = [s for s in sampler.samples if start <= s[0] <= end]
        duration = samples[-1][0] - samples[0][0]
        return {
            'engine': engine, 'sample_seconds': round(duration, 3),
            'cpu_percent_one_core': round(100 * (samples[-1][3] - samples[0][3]) / duration, 2),
            'median_private_mib': round(statistics.median(s[1] for s in samples) / 2**20, 2),
            'samples': len(samples), 'initial_bytes': initial_bytes, 'update_bytes': sizes,
            'reconnect_bytes': reconnect_bytes, 'update_latency_ms': latency,
        }
    finally:
        sampler.close()
        if process.poll() is None:
            children = []
            with suppress(psutil.NoSuchProcess):
                children = psutil.Process(process.pid).children(recursive=True)
            for child in reversed(children):
                with suppress(psutil.NoSuchProcess):
                    child.terminate()
            process.kill()
            process.wait(10)
            psutil.wait_procs(children, timeout=3)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=['electron', 'rust'])
    parser.add_argument('exe', type=Path)
    parser.add_argument('--scanner', type=Path)
    args = parser.parse_args()
    if args.engine == 'rust' and not args.scanner:
        parser.error('Rust requires --scanner')
    with tempfile.TemporaryDirectory(prefix='token-monitor-hub-') as directory:
        result = measure(args.engine, args.exe.resolve(strict=True),
                         args.scanner.resolve(strict=True) if args.scanner else None, Path(directory))
        print(json.dumps(result))


if __name__ == '__main__':
    main()
