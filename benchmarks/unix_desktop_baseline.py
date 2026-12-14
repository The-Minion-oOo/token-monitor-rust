"""Measure the Rust desktop and Javis from verified macOS or Linux packages."""

import argparse
from contextlib import ExitStack, suppress
from datetime import datetime
from hashlib import file_digest
import json
import os
from pathlib import Path
import platform
from queue import Empty, Queue
import signal
import shutil
from statistics import median
import subprocess
import sys
import tempfile
import threading
import time

from native_desktop import contains
from windows_baseline import (
    ProcessSamples, measure_electron, measure_hidden, measure_visible, port_for_run,
    roots_and_settings, send_command, write_fixture,
)


STARTS = 3
UPDATES = 2
IDLE_SECONDS = 60
TODAY = 28_000


def digest(path):
    with path.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def x11_session(root, stack):
    from linux_acceptance import configure_desktop, desktop_process, start_xvfb
    from linux_desktop import isolated_env

    root.mkdir()
    env = isolated_env(root)
    env.update(DBUS_SESSION_BUS_ADDRESS=os.environ['DBUS_SESSION_BUS_ADDRESS'],
               GDK_BACKEND='x11', XDG_CURRENT_DESKTOP='XFCE', XDG_SESSION_TYPE='x11',
               LIBGL_ALWAYS_SOFTWARE='1')
    runtime = root / 'runtime'
    runtime.mkdir(mode=0o700)
    env['XDG_RUNTIME_DIR'] = str(runtime)
    start_xvfb(root, env, stack)
    panel = configure_desktop(root, 'x11', env, stack)
    stack.enter_context(desktop_process(panel, env, root / 'panel.log'))
    return {key: env[key] for key in ('DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', 'GDK_BACKEND',
                                     'XDG_RUNTIME_DIR', 'LIBGL_ALWAYS_SOFTWARE')}


def measure_native(process, started, workload, result):
    frames = Queue()

    def read_frames():
        try:
            for line in process.stdout:
                if line.startswith(b'{'):
                    frames.put(json.loads(line))
        except (OSError, ValueError) as error:
            frames.put(error)
        finally:
            frames.put(None)

    reader = threading.Thread(target=read_frames, daemon=True)
    reader.start()

    def wait(timeout=90, **expected):
        deadline = time.perf_counter() + timeout
        last = None
        while time.perf_counter() < deadline:
            try:
                last = frames.get(timeout=max(0, deadline - time.perf_counter()))
            except Empty:
                break
            if last is None:
                raise RuntimeError('Native desktop exited before showing the expected usage')
            if isinstance(last, Exception):
                raise RuntimeError('Invalid native benchmark frame') from last
            if contains(last, expected):
                return time.perf_counter()
        raise TimeoutError(f'Native desktop did not report {expected}; last frame was {last}')

    initial = wait(page='Home', period='Today', visible=True, tokens=TODAY, stale=False)
    result['startup_ms'] = round((initial - started) * 1000)
    if workload is not None:
        send_command(process, 'dashboard')
        wait(page='Dashboard', period='Today', visible=True, tokens=TODAY, stale=False)
        measure_visible(result, workload, TODAY, IDLE_SECONDS, lambda tokens, _mark:
                        wait(125, page='Dashboard', period='Today', visible=True, tokens=tokens, stale=False))
        send_command(process, 'toggle' if sys.platform == 'darwin' else 'hide')
        wait(18, visible=False)
        measure_hidden(result, IDLE_SECONDS)
    send_command(process, 'quit')
    if process.wait(timeout=15) != 0:
        raise RuntimeError('Native desktop did not exit cleanly')
    reader.join(timeout=2)


def observe(args, display, kind, root, workload=None):
    profile, env = roots_and_settings(root)
    env.update(display, TZ='UTC', CFFIXED_USER_HOME=env['HOME'],
               XDG_CONFIG_HOME=str(root / 'config'), XDG_STATE_HOME=str(root / 'state'),
               TMPDIR=env['TMP'])
    settings_file = profile / 'settings.json'
    settings = json.loads(settings_file.read_text(encoding='utf-8'))
    settings.update(showTrayIcon=True, windowBounds={'x': 100, 'y': 100, 'width': 420, 'height': 610})
    settings_file.write_text(json.dumps(settings), encoding='utf-8')
    scanner = args.scanner
    native = kind == 'rust'
    if native:
        shutil.copytree(root / 'tokscale/cache', profile / 'tokscale/cache', dirs_exist_ok=True)
        command = [str(args.rust), '--benchmark', '--profile', str(profile), '--scanner', str(scanner)]
    else:
        port = port_for_run()
        command = [str(args.javis), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
                   '--remote-debugging-address=127.0.0.1', '--no-first-run',
                   '--disable-backgrounding-occluded-windows']
        if sys.platform == 'linux':
            command.extend(['--ozone-platform=x11', '--no-sandbox'])
    result = {}
    started = time.perf_counter()
    with (root / f'{kind}.log').open('ab') as log:
        process = subprocess.Popen(command, cwd=root, env=env, start_new_session=True,
                                   stdin=subprocess.PIPE if native else subprocess.DEVNULL,
                                   stdout=subprocess.PIPE if native else log, stderr=log)
        sampler = None
        try:
            sampler = ProcessSamples(process.pid, scanner.name, memory_field='rss')
            if native:
                measure_native(process, started, workload, result)
            else:
                measure_electron(process, port, started, TODAY, workload, IDLE_SECONDS, result,
                                 startup_timeout=90, expected_scanner=scanner)
                if process.returncode != 0:
                    raise RuntimeError('Javis did not exit cleanly')
        finally:
            with suppress(ProcessLookupError):
                os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=10)
            if sampler is not None:
                sampler.close()
            if native:
                process.stdin.close()
                process.stdout.close()

    startup_done = started + result['startup_ms'] / 1000
    initial = [sample for sample in sampler.samples if sample[0] <= startup_done]
    if len(initial) < 2 or not any(sample[1] > 0 for sample in initial):
        raise RuntimeError('Too few startup memory samples')
    result['startup_samples'] = len(initial)
    result['startup_peak_rss_bytes'] = max(sample[1] for sample in initial)
    for label, first, last in result.pop('idle_intervals', []):
        samples = [sample for sample in sampler.samples if first <= sample[0] <= last]
        if (len(samples) < 2 or samples[-1][0] - samples[0][0] < IDLE_SECONDS * 0.95
                or not any(sample[1] > 0 for sample in samples)):
            raise RuntimeError(f'Incomplete sampling window for {label}')
        elapsed = samples[-1][0] - samples[0][0]
        result[label] = {'rss_bytes': median(sample[1] for sample in samples),
                         'cpu_s_per_minute': 60 * (samples[-1][3] - samples[0][3]) / elapsed,
                         'samples': len(samples)}
    result.pop('update_interval', None)
    return result


def run(args, root, stack):
    display = x11_session(root / 'desktop', stack) if sys.platform == 'linux' else {}
    results = {kind: [] for kind in ('rust', 'javis')}
    day = datetime.now().date()
    for index in range(STARTS + 1):
        order = ('rust', 'javis') if index % 2 == 0 else ('javis', 'rust')
        for kind in order:
            profile = root / f'{kind}-{index}'
            *paths, expected = write_fixture(profile, 'large')
            assert expected == TODAY
            if index == STARTS:
                results[kind].append(dict(kind='live', **observe(args, display, kind, profile, (paths, UPDATES))))
            else:
                for mode in ('fresh', 'warm'):
                    results[kind].append(dict(kind=mode, **observe(args, display, kind, profile)))
            assert datetime.now().date() == day, 'Local calendar date changed during the benchmark'
    return results


def summarize(results):
    summary = {}
    for kind, rows in results.items():
        assert [row['kind'] for row in rows] == ['fresh', 'warm'] * STARTS + ['live']
        live = rows[-1]
        assert live['initial_tokens'] == TODAY
        assert [row['tokens'] for row in live['updates']] == [28_140, 28_350]
        assert [row['source'] for row in live['updates']] == ['codex', 'claude']
        summary[kind] = {
            'fresh_ms': median(row['startup_ms'] for row in rows if row['kind'] == 'fresh'),
            'warm_ms': median(row['startup_ms'] for row in rows if row['kind'] == 'warm'),
            'edit_ms': median(row['ms'] for row in live['updates']),
            'dashboard_rss_mib': round(live['dashboard']['rss_bytes'] / 2**20, 1),
            'hidden_rss_mib': round(live['hidden']['rss_bytes'] / 2**20, 1),
            'hidden_cpu_s_per_minute': round(live['hidden']['cpu_s_per_minute'], 2),
            'dashboard_samples': live['dashboard']['samples'],
            'hidden_samples': live['hidden']['samples'],
        }
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('rust', 'javis', 'scanner', 'rust-artifact', 'javis-artifact', 'output'):
        parser.add_argument('--' + name, type=Path, required=True)
    args = parser.parse_args()
    if not __debug__ or sys.platform not in ('darwin', 'linux'):
        parser.error('Use native macOS or Linux with assertions enabled')
    for name in ('rust', 'javis', 'scanner', 'rust_artifact', 'javis_artifact'):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    os.environ['TZ'] = 'UTC'
    time.tzset()
    metadata = {'platform': platform.system(), 'architecture': platform.machine(),
                'os_release': platform.mac_ver()[0] if sys.platform == 'darwin' else platform.release(),
                'fresh_and_warm_runs': STARTS, 'live_runs': 1, 'updates': UPDATES,
                'idle_seconds': IDLE_SECONDS, 'scanner_sha256': digest(args.scanner),
                'rust_artifact_sha256': digest(args.rust_artifact),
                'javis_artifact_sha256': digest(args.javis_artifact),
                'rust_exe_sha256': digest(args.rust)}
    with tempfile.TemporaryDirectory(prefix='token-monitor-desktop-benchmark-') as folder, ExitStack() as stack:
        metadata['runs'] = run(args, Path(folder), stack)
    metadata['summary'] = summarize(metadata['runs'])
    output = json.dumps(metadata, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(json.dumps({key: value for key, value in metadata.items() if key != 'runs'}))


if __name__ == '__main__':
    main()
