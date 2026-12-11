"""Measure the released Windows app against generated local usage logs."""

import argparse
from collections import defaultdict
from contextlib import closing
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit
from urllib.request import ProxyHandler, build_opener
import uuid

import psutil
import websocket


HTTP = build_opener(ProxyHandler({}))
INTERVAL = 0.05
READY_TIMEOUT = 25
APP_PAGE = 'renderer/index.html'
DASHBOARD_PAGE = 'renderer/dashboard/dashboard.html'
SYSTEM_ENV = {'SYSTEMROOT', 'WINDIR', 'SYSTEMDRIVE', 'COMSPEC', 'PATHEXT', 'PATH',
              'OS', 'NUMBER_OF_PROCESSORS', 'PROCESSOR_ARCHITECTURE', 'PROGRAMDATA',
              'PROGRAMFILES', 'PROGRAMFILES(X86)', 'PROGRAMW6432', 'PUBLIC'}


def read_json(url):
    with HTTP.open(url, timeout=0.5) as response:
        return json.load(response)


def repeat_until(action, description, process, timeout=READY_TIMEOUT):
    deadline = time.perf_counter() + timeout
    while time.perf_counter() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f'App exited while checking {description}')
        try:
            value = action()
        except websocket.WebSocketTimeoutException:
            value = None
        if value is not None:
            return value
        time.sleep(INTERVAL)
    raise TimeoutError(f'Timed out checking {description}')


class DevTools:
    def __init__(self, url):
        self.socket = websocket.create_connection(url, timeout=3, suppress_origin=True,
                                                  http_no_proxy=['127.0.0.1'])
        self.seq = 0

    def call(self, method, params=None):
        self.seq += 1
        self.socket.send(json.dumps({'id': self.seq, 'method': method, 'params': params or {}}))
        while True:
            event = json.loads(self.socket.recv())
            if event.get('id') == self.seq:
                if 'error' in event:
                    raise RuntimeError(event['error'])
                return event.get('result', {})

    def evaluate(self, expression):
        result = self.call('Runtime.evaluate', {
            'expression': expression, 'returnByValue': True, 'awaitPromise': True,
        })
        if 'exceptionDetails' in result:
            raise RuntimeError(result['exceptionDetails'].get('text', 'Renderer evaluation failed'))
        return result['result'].get('value')

    def close(self):
        self.socket.close(timeout=0.2)


def iso(timestamp):
    return timestamp.astimezone(timezone.utc).isoformat(timespec='milliseconds').replace('+00:00', 'Z')


def json_lines(path, records, mode='w'):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open(mode, encoding='utf-8', newline='\n') as output:
        output.writelines(json.dumps(record) + '\n' for record in records)


def codex_turn(timestamp, turns):
    def usage(count):
        return {'input_tokens': 100 * count, 'cached_input_tokens': 0,
                'output_tokens': 40 * count, 'reasoning_output_tokens': 0,
                'total_tokens': 140 * count}

    return {'timestamp': iso(timestamp), 'type': 'event_msg', 'payload': {
        'type': 'token_count', 'info': {'last_token_usage': usage(1), 'total_token_usage': usage(turns)},
    }}


def claude_turn(timestamp, session, turn):
    return {'timestamp': iso(timestamp), 'type': 'assistant', 'sessionId': session,
            'uuid': str(uuid.uuid5(uuid.UUID(session), str(turn))), 'message': {
                'id': f'bench-{session}-{turn}', 'role': 'assistant', 'model': 'claude-sonnet-4-6',
                'content': [{'type': 'text', 'text': 'Synthetic response.'}],
                'usage': {'input_tokens': 150, 'output_tokens': 60},
            }}


def write_fixture(root, scale):
    home = root / 'home'
    now = datetime.now().astimezone()
    today = now.replace(hour=0, minute=0, second=0, microsecond=0)
    turn_time = max(today, now - timedelta(minutes=10))
    today_pairs, history_pairs = (1, 0) if scale == 'small' else (80, 1500)
    work = str(root / 'synthetic-project')
    for number in range(today_pairs + history_pairs):
        stamp = turn_time if number < today_pairs else today - timedelta(days=1 + number % 29, hours=-12)
        codex_id = str(uuid.uuid5(uuid.NAMESPACE_URL, f'token-monitor-benchmark/codex/{number}'))
        claude_id = str(uuid.uuid5(uuid.NAMESPACE_URL, f'token-monitor-benchmark/claude/{number}'))
        codex = (home / '.codex' / 'sessions' / stamp.strftime('%Y/%m/%d') /
                 f'rollout-{stamp:%Y-%m-%dT%H-%M-%S}-{codex_id}.jsonl')
        claude = home / '.claude' / 'projects' / 'benchmark' / f'{claude_id}.jsonl'
        header = {'id': codex_id, 'timestamp': iso(stamp), 'cwd': work, 'originator': 'codex_cli_rs'}
        json_lines(codex, [
            {'timestamp': iso(stamp), 'type': 'session_meta', 'payload': header},
            {'timestamp': iso(stamp), 'type': 'turn_context', 'payload': {'model': 'gpt-5.4', 'cwd': work}},
            codex_turn(stamp, 1),
        ])
        json_lines(claude, [claude_turn(stamp, claude_id, 1)])
        if number == 0:
            active_codex, active_claude, active_claude_id = codex, claude, claude_id
    return active_codex, active_claude, active_claude_id, today_pairs * 350


def usage_number(client, selector):
    value = client.evaluate(f'''(() => {{
      const node = document.getElementById({json.dumps(selector)});
      if (!node || !node.getClientRects().length || document.hidden) return null;
      return node.textContent.trim();
    }})()''')
    if value is None:
        return None
    digits = value.replace(',', '').replace('\u202f', '').replace('\xa0', '')
    return int(digits) if digits.isascii() and digits.isdecimal() else None


def wait_total(client, selector, expected, process):
    last = None

    def check():
        nonlocal last
        last = usage_number(client, selector)
        return time.perf_counter() if last == expected else None

    try:
        return repeat_until(check, f'{selector} = {expected}', process)
    except TimeoutError as error:
        diagnostic = client.evaluate(f'''window.tokenMonitor.getStats().then(result => ({{
          visibility: document.visibilityState,
          display: document.getElementById({json.dumps(selector)})?.textContent,
          today: result?.periods?.today?.totalTokens ?? result?.stats?.periods?.today?.totalTokens,
          pending: result?.pendingPeriods ?? result?.stats?.pendingPeriods,
        }}))''')
        raise TimeoutError(f'{error}, last total was {last}, renderer state: {diagnostic}') from error


class ProcessSamples:
    def __init__(self, pid):
        self.root = psutil.Process(pid)
        self.samples = []
        self.cpu_by_process = defaultdict(float)
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.collect, daemon=True)
        self.thread.start()

    def collect(self):
        while not self.stop.is_set():
            try:
                processes = [self.root, *self.root.children(recursive=True)]
            except psutil.NoSuchProcess:
                break
            app_private = 0
            scanner_private = 0
            for process in processes:
                try:
                    with process.oneshot():
                        memory = process.memory_info()
                        cpu = process.cpu_times()
                        key = (process.pid, process.create_time())
                        self.cpu_by_process[key] = max(self.cpu_by_process[key], cpu.user + cpu.system)
                        if process.name().lower() == 'tokscale.exe':
                            scanner_private += memory.private
                        app_private += memory.private
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    continue
            self.samples.append((time.perf_counter(), app_private, scanner_private, sum(self.cpu_by_process.values())))
            self.stop.wait(INTERVAL)

    def close(self):
        self.stop.set()
        self.thread.join(3)


def port_for_run():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def roots_and_settings(root):
    directories = {name: root / name for name in ('home', 'profile', 'roaming', 'local', 'tokscale')}
    for directory in directories.values():
        directory.mkdir(parents=True, exist_ok=True)
    env = {key: value for key, value in os.environ.items() if key.upper() in SYSTEM_ENV}
    env.update({key: str(value) for key, value in {
        'HOME': directories['home'], 'USERPROFILE': directories['home'], 'APPDATA': directories['roaming'],
        'LOCALAPPDATA': directories['local'], 'TOKSCALE_CONFIG_DIR': directories['tokscale'],
        'TOKEN_MONITOR_SHARED_DIR': root / 'shared',
        'TOKSCALE_PRICING_CACHE_ONLY': '1', 'XDG_CACHE_HOME': root / 'cache',
        'CODEX_HOME': directories['home'] / '.codex', 'CLAUDE_CONFIG_DIR': directories['home'] / '.claude',
        'TEMP': root / 'tmp', 'TMP': root / 'tmp',
    }.items()})
    (root / 'tmp').mkdir(exist_ok=True)
    cache = directories['tokscale'] / 'cache'
    cache.mkdir(exist_ok=True)
    for provider in ('litellm', 'openrouter', 'models-dev'):
        (cache / f'pricing-{provider}.json').write_text(
            json.dumps({'timestamp': int(time.time()), 'data': {}}), encoding='utf-8',
        )
    settings = directories['profile'] / 'settings.json'
    if not settings.exists():
        settings.write_text(json.dumps({
            'deviceId': 'benchmark-windows', 'hubMode': 'local', 'clients': 'codex,claude',
            'windowBehavior': 'normal', 'alwaysOnTop': False, 'trayMode': False, 'language': 'en',
            'windowBounds': {'x': 80, 'y': 120, 'width': 340, 'height': 650},
            'tokenNumberAnimation': 'count', 'reduceMotion': 'on', 'showCompactTotalTokens': False,
            'limitsEnabled': False, 'pluginsEnabled': False, 'wslScanEnabled': False,
            'discordRpcEnabled': False, 'automaticAppUpdates': False, 'collectionMode': 'live',
            'edgeDockEnabled': False, 'floatingBubbleEnabled': False, 'codexDotsEnabled': False,
            'lastViewState': {'period': 'today', 'breakdown': 'home'},
        }), encoding='utf-8')
    return directories['profile'], env


def run_app(exe, root, expected, workload=None, idle_seconds=20):
    profile, env = roots_and_settings(root)
    port = port_for_run()
    url = f'http://127.0.0.1:{port}'
    started = time.perf_counter()
    with (root / 'app.log').open('ab') as log:
        process = subprocess.Popen([
            str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
            '--remote-debugging-address=127.0.0.1', '--no-first-run',
            '--disable-backgrounding-occluded-windows',
        ], env=env, cwd=root, stdout=log, stderr=log, stdin=subprocess.DEVNULL)
    sampler = ProcessSamples(process.pid)
    browser = None
    result = {}

    def target(page):
        observed = []

        def connect_page():
            try:
                targets = read_json(f'{url}/json/list')
            except (OSError, ValueError):
                return None
            observed[:] = [urlsplit(p['url']).path.replace('\\', '/') for p in targets]
            return next((p['webSocketDebuggerUrl'] for p, path in zip(targets, observed)
                         if path.endswith(page)), None)

        try:
            return DevTools(repeat_until(connect_page, page, process))
        except TimeoutError as error:
            names = [Path(path).name for path in observed]
            raise TimeoutError(f'{error}, renderer files observed: {names}') from error

    try:
        with closing(target(APP_PAGE)) as main:
            repeat_until(
                lambda: True if main.evaluate('Boolean(window.tokenMonitor?.getSettings)') else None,
                'renderer preload', process,
            )
            profile_id = main.evaluate('window.tokenMonitor.getSettings().then(s => s.deviceId)')
            if profile_id != 'benchmark-windows':
                raise RuntimeError('The app did not pick up the benchmark profile')
            result['startup_ms'] = round((wait_total(main, 'totalTokens', expected, process) - started) * 1000)
            if workload is not None:
                exercise(main, target, process, result, workload, expected, idle_seconds)
        if process.poll() is None:
            browser = DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])
            try:
                browser.call('Browser.close')
            except (OSError, websocket.WebSocketException):
                pass
            process.wait(timeout=12)
        return result
    finally:
        if browser is not None:
            browser.close()
        if process.poll() is None:
            owned_children = sampler.root.children(recursive=True)
            for child in reversed(owned_children):
                try:
                    child.terminate()
                except psutil.NoSuchProcess:
                    pass
            process.terminate()
            process.wait(timeout=10)
        sampler.close()
        if sampler.samples:
            startup_end = started + result.get('startup_ms', 0) / 1000
            startup_samples = [s for s in sampler.samples if s[0] <= startup_end]
            result['startup_samples'] = len(startup_samples)
            result['startup_peak_private_bytes'] = max((s[1] for s in startup_samples if s[1]), default=None)
            result['startup_peak_scanner_private_bytes'] = max((s[2] for s in startup_samples if s[2]), default=None)
            if 'update_interval' in result:
                start, end = result.pop('update_interval')
                samples = [s for s in sampler.samples if start <= s[0] <= end]
                result['update_peak_private_bytes'] = max((s[1] for s in samples if s[1]), default=None)
                result['update_peak_scanner_private_bytes'] = max((s[2] for s in samples if s[2]), default=None)
            for name, start, end in result.pop('idle_intervals', []):
                samples = [s for s in sampler.samples if start <= s[0] <= end]
                if len(samples) >= 2:
                    private = sorted(s[1] for s in samples)
                    cpu = 60 * (samples[-1][3] - samples[0][3]) / (samples[-1][0] - samples[0][0])
                    result[name] = {'private_bytes': private[len(private) // 2],
                                    'cpu_s_per_minute': round(cpu, 3), 'samples': len(samples)}


def exercise(main, target, process, result, workload, expected, idle_seconds):
    paths, updates = workload
    codex, claude, claude_id = paths
    main.evaluate('window.tokenMonitor.openDashboard()')
    result['updates'] = []
    result['initial_tokens'] = expected
    with closing(target(DASHBOARD_PAGE)) as dashboard:
        wait_total(dashboard, 'dashHeroTokens', expected, process)
        time.sleep(3)
        idle_start = time.perf_counter()
        time.sleep(idle_seconds)
        result['idle_intervals'] = [('dashboard', idle_start, time.perf_counter())]
        update_start = time.perf_counter()
        for turn in range(updates):
            source = 'codex' if turn % 2 == 0 else 'claude'
            now = datetime.now().astimezone()
            mark = time.perf_counter()
            if source == 'codex':
                json_lines(codex, [codex_turn(now, turn // 2 + 2)], 'a')
                expected += 140
            else:
                json_lines(claude, [claude_turn(now, claude_id, turn // 2 + 2)], 'a')
                expected += 210
            visible = wait_total(dashboard, 'dashHeroTokens', expected, process)
            result['updates'].append({'source': source, 'tokens': expected, 'ms': round((visible - mark) * 1000)})
            time.sleep(0.25)
        result['update_interval'] = (update_start, time.perf_counter())
        dashboard.evaluate('window.tokenMonitor.dashboard.close()')
    main.evaluate('window.tokenMonitor.close()')
    repeat_until(lambda: True if main.evaluate('document.hidden') else None, 'hidden main window', process)
    time.sleep(3)
    idle_start = time.perf_counter()
    time.sleep(idle_seconds)
    result['idle_intervals'].append(('hidden', idle_start, time.perf_counter()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scale', choices=('small', 'large'), required=True)
    parser.add_argument('--starts', type=int, default=5)
    parser.add_argument('--updates', type=int, default=8)
    parser.add_argument('--idle-seconds', type=int, default=30)
    parser.add_argument('--live-runs', type=int, default=1)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.starts < 0 or args.updates < 0 or args.idle_seconds < 1 or args.live_runs < 1:
        parser.error('Use positive idle and live run counts, and zero or more starts and updates')
    exe = args.exe.resolve(strict=True)
    resources = exe.parent / 'resources'
    scanner, = (resources / 'app.asar.unpacked').rglob('tokscale.exe')
    with scanner.open('rb') as binary, (resources / 'app.asar').open('rb') as bundle:
        scanner_digest = hashlib.file_digest(binary, 'sha256').hexdigest()
        bundle_digest = hashlib.file_digest(bundle, 'sha256').hexdigest()
    calendar_date = datetime.now().date()
    output = {'scale': args.scale, 'scanner_sha256': scanner_digest, 'app_asar_sha256': bundle_digest,
              'windows_build': os.sys.getwindowsversion().build, 'idle_seconds': args.idle_seconds,
              'sample_target_ms': round(INTERVAL * 1000), 'runs': []}

    def record(run):
        if datetime.now().date() != calendar_date:
            raise RuntimeError('The local date changed during the benchmark. Restart with a new output file.')
        output['runs'].append(run)
        args.output.write_text(json.dumps(output, indent=2) + '\n', encoding='utf-8')
        print(json.dumps(run), flush=True)

    def measure(kind, root, expected, workload=None, **metadata):
        try:
            result = run_app(exe, root, expected, workload, args.idle_seconds)
        except (OSError, RuntimeError, websocket.WebSocketException) as error:
            record({'kind': 'failed', 'phase': kind, 'reason': type(error).__name__})
            print(f'{kind} run failed: {error}', flush=True)
            return
        record({'kind': kind, **metadata, **result})

    with tempfile.TemporaryDirectory(prefix='token-monitor-baseline-') as directory:
        benchmark_root = Path(directory)
        roots = []
        for index in range(args.starts):
            root = benchmark_root / f'profile-{index + 1}'
            *paths, expected = write_fixture(root, args.scale)
            roots.append((root, expected))
            measure('fresh', root, expected)
        for root, expected in roots:
            anchor_present = (root / 'shared' / 'collector-anchor.json').exists()
            measure('warm', root, expected, anchor_present=anchor_present)
        for index in range(args.live_runs if args.updates else 0):
            root = benchmark_root / f'live-{index + 1}'
            *paths, expected = write_fixture(root, args.scale)
            measure('live', root, expected, (paths, args.updates))


if __name__ == '__main__':
    main()
