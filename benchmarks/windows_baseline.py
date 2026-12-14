"""Measure a Windows Token Monitor app against generated local usage logs."""

import argparse
from collections import defaultdict
from contextlib import closing, suppress
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
from queue import Empty, Queue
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

    def call(self, method, params=None, *, read_timeout=None):
        self.seq += 1
        self.socket.send(json.dumps({'id': self.seq, 'method': method, 'params': params or {}}))
        deadline = None if read_timeout is None else time.perf_counter() + read_timeout
        previous_timeout = self.socket.gettimeout()
        try:
            while True:
                if deadline is not None:
                    remaining = deadline - time.perf_counter()
                    if remaining <= 0:
                        raise websocket.WebSocketTimeoutException(f'Timed out waiting for {method}')
                    self.socket.settimeout(remaining)
                event = json.loads(self.socket.recv())
                if event.get('id') == self.seq:
                    if 'error' in event:
                        raise RuntimeError(event['error'])
                    return event.get('result', {})
        finally:
            if deadline is not None:
                self.socket.settimeout(previous_timeout)

    def evaluate(self, expression, *, read_timeout=None):
        result = self.call('Runtime.evaluate', {
            'expression': expression, 'returnByValue': True, 'awaitPromise': True,
        }, read_timeout=read_timeout)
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


def fixture_timestamps(scale, now):
    today = now.replace(hour=0, minute=0, second=0, microsecond=0)
    turn_time = max(today, now - timedelta(minutes=10))
    today_pairs, history_pairs = (1, 0) if scale == 'small' else (80, 1500)
    for number in range(today_pairs + history_pairs):
        yield turn_time if number < today_pairs else today - timedelta(days=1 + number % 29, hours=-12)


def fixture_history(scale, now):
    daily = defaultdict(int)
    for stamp in fixture_timestamps(scale, now):
        daily[stamp.date()] += 350
    today = now.date()
    month_start = today.replace(day=1)
    first_of_last30 = today - timedelta(days=29)
    return {
        'yesterday': daily.get(today - timedelta(days=1), 0),
        'month': sum(tokens for day, tokens in daily.items() if month_start <= day <= today),
        'last30': sum(tokens for day, tokens in daily.items() if first_of_last30 <= day <= today),
    }


def write_fixture(root, scale):
    home = root / 'home'
    now = datetime.now().astimezone()
    work = str(root / 'synthetic-project')
    today_tokens = 0
    for number, stamp in enumerate(fixture_timestamps(scale, now)):
        if stamp.date() == now.date():
            today_tokens += 350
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
    return active_codex, active_claude, active_claude_id, today_tokens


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


def wait_total(client, selector, expected, process, timeout=READY_TIMEOUT):
    last = None

    def check():
        nonlocal last
        last = usage_number(client, selector)
        return time.perf_counter() if last == expected else None

    try:
        return repeat_until(check, f'{selector} = {expected}', process, timeout)
    except TimeoutError as error:
        diagnostic = client.evaluate(f'''window.tokenMonitor.getStats().then(result => ({{
          visibility: document.visibilityState,
          display: document.getElementById({json.dumps(selector)})?.textContent,
          today: result?.periods?.today?.totalTokens ?? result?.stats?.periods?.today?.totalTokens,
          pending: result?.pendingPeriods ?? result?.stats?.pendingPeriods,
        }}))''')
        raise TimeoutError(f'{error}, last total was {last}, renderer state: {diagnostic}') from error


class ProcessSamples:
    def __init__(self, pid, scanner_name='tokscale.exe', memory_field='private'):
        self.root = psutil.Process(pid)
        self.scanner_name = scanner_name.lower()
        self.memory_field = memory_field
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
                        memory = getattr(process.memory_info(), self.memory_field)
                        cpu = process.cpu_times()
                        key = (process.pid, process.create_time())
                        self.cpu_by_process[key] = max(self.cpu_by_process[key], cpu.user + cpu.system)
                        if process.name().lower() == self.scanner_name:
                            scanner_private += memory
                        app_private += memory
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
    directories = {name: root / name for name in ('home', 'profile', 'roaming', 'local', 'tokscale', 'xdg-data', 'reasonix')}
    for directory in directories.values():
        directory.mkdir(parents=True, exist_ok=True)
    env = {key: value for key, value in os.environ.items() if key.upper() in SYSTEM_ENV}
    env.update({key: str(value) for key, value in {
        'HOME': directories['home'], 'USERPROFILE': directories['home'], 'APPDATA': directories['roaming'],
        'LOCALAPPDATA': directories['local'], 'TOKSCALE_CONFIG_DIR': directories['tokscale'],
        'TOKEN_MONITOR_SHARED_DIR': root / 'shared',
        'TOKSCALE_PRICING_CACHE_ONLY': '1', 'XDG_CACHE_HOME': root / 'cache',
        'XDG_DATA_HOME': directories['xdg-data'],
        'REASONIX_STATE_HOME': directories['reasonix'],
        'CODEX_HOME': directories['home'] / '.codex', 'CLAUDE_CONFIG_DIR': directories['home'] / '.claude',
        'TEMP': root / 'tmp', 'TMP': root / 'tmp',
    }.items()})
    (root / 'tmp').mkdir(exist_ok=True)
    # An existing XDG database prevents native Windows Zed path discovery in a fixture.
    zed = directories['xdg-data'] / 'zed/threads/threads.db'
    zed.parent.mkdir(parents=True, exist_ok=True)
    if not zed.exists():
        zed.touch()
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


def measure_electron(process, port, started, expected, workload, idle_seconds, result,
                     *, startup_timeout=READY_TIMEOUT, expected_scanner=None):
    url = f'http://127.0.0.1:{port}'
    browser = None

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
            return DevTools(repeat_until(connect_page, page, process, startup_timeout))
        except TimeoutError as error:
            names = [Path(path).name for path in observed]
            raise TimeoutError(f'{error}, renderer files observed: {names}') from error

    try:
        with closing(target(APP_PAGE)) as main:
            repeat_until(
                lambda: True if main.evaluate('Boolean(window.tokenMonitor?.getSettings)') else None,
                'renderer preload', process, startup_timeout,
            )
            profile_id = main.evaluate('window.tokenMonitor.getSettings().then(s => s.deviceId)',
                                       read_timeout=startup_timeout)
            if profile_id != 'benchmark-windows':
                raise RuntimeError('The app did not pick up the benchmark profile')
            result['startup_ms'] = round(
                (wait_total(main, 'totalTokens', expected, process, startup_timeout) - started) * 1000)
            if expected_scanner is not None:
                status = main.evaluate('window.tokenMonitor.getTokscaleStatus().then(value => value.current)',
                                       read_timeout=startup_timeout)
                if not status or status['source'] != 'bundled' or Path(status['path']).resolve() != expected_scanner:
                    raise RuntimeError('Javis did not use the expected bundled scanner')
            if workload is not None:
                exercise(main, target, process, result, workload, expected, idle_seconds)
        if process.poll() is None:
            browser = DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])
            try:
                browser.call('Browser.close')
            except (OSError, websocket.WebSocketException):
                pass
            process.wait(timeout=12)
    finally:
        if browser is not None:
            browser.close()


class RenderEvents:
    def __init__(self, process):
        self.events = Queue()
        self.thread = threading.Thread(target=self.read, args=(process.stdout,), daemon=True)
        self.thread.start()

    def read(self, stream):
        try:
            for line in stream:
                received = time.perf_counter()
                event = json.loads(line)
                if not isinstance(event, dict):
                    raise ValueError('Expected a JSON object')
                self.events.put((received, event))
        except (ValueError, OSError) as error:
            self.events.put(RuntimeError(f'Invalid benchmark event: {error}'))
        finally:
            self.events.put(RuntimeError('App closed the benchmark event stream'))

    def wait(self, after, **expected):
        deadline = time.perf_counter() + READY_TIMEOUT
        received_at = {}
        last = {}
        while expected:
            try:
                item = self.events.get(timeout=max(0, deadline - time.perf_counter()))
            except Empty:
                break
            if isinstance(item, Exception):
                raise item
            received, event = item
            if received > deadline:
                break
            name = event.get('event')
            if received < after or not isinstance(name, str) or name not in expected:
                continue
            fields = expected[name]
            last[name] = {key: event.get(key) for key in fields}
            if all(type(last[name][key]) is int and last[name][key] == value for key, value in fields.items()):
                received_at[name] = received
                del expected[name]
        if expected:
            raise TimeoutError(f'Timed out waiting for {expected}, last observed {last}')
        return received_at


def send_command(process, command):
    process.stdin.write((command + '\n').encode('ascii'))
    process.stdin.flush()


def measure_rust(process, events, started, expected, workload, idle_seconds, result, history=None):
    def wait_totals(total, mark):
        required = {'render': {'tokens': total}}
        if history is not None:
            added = total - expected
            required['history'] = {**history, 'month': history['month'] + added, 'last30': history['last30'] + added}
        return events.wait(mark, **required)

    ready = wait_totals(expected, started)
    result['startup_ms'] = round((ready['render'] - started) * 1000)
    if history is not None:
        result['history_ready_ms'] = round((ready['history'] - started) * 1000)
        result['initial_history_tokens'] = history
    if workload is not None:
        measure_visible(result, workload, expected, idle_seconds,
                        lambda total, mark: wait_totals(total, mark)['render'])
        mark = time.perf_counter()
        send_command(process, 'hide')
        events.wait(mark, hidden={})
        measure_hidden(result, idle_seconds)
    send_command(process, 'quit')
    if process.wait(timeout=12) != 0:
        raise RuntimeError(f'App exited with code {process.returncode}')


def run_app(exe, root, expected, workload=None, idle_seconds=20, *, app, rust_scanner=None, history=None):
    profile, env = roots_and_settings(root)
    if app == 'electron':
        port = port_for_run()
        command = [
            str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
            '--remote-debugging-address=127.0.0.1', '--no-first-run',
            '--disable-backgrounding-occluded-windows',
        ]
    else:
        command = [str(exe), '--benchmark']
        if rust_scanner is not None:
            command.extend(['--scanner', str(rust_scanner)])
    started = time.perf_counter()
    with (root / 'app.log').open('ab') as log:
        process = subprocess.Popen(command, env=env, cwd=root, stderr=log,
                                   stdout=log if app == 'electron' else subprocess.PIPE,
                                   stdin=subprocess.DEVNULL if app == 'electron' else subprocess.PIPE)
    events = None
    result = {}
    sampler = None
    try:
        if app == 'rust':
            events = RenderEvents(process)
        sampler = ProcessSamples(process.pid, rust_scanner.name if rust_scanner else 'tokscale.exe')
        if events is None:
            measure_electron(process, port, started, expected, workload, idle_seconds, result)
        else:
            measure_rust(process, events, started, expected, workload, idle_seconds, result, history)
        return result
    finally:
        if process.poll() is None:
            try:
                owned_children = psutil.Process(process.pid).children(recursive=True)
            except psutil.NoSuchProcess:
                owned_children = []
            for child in reversed(owned_children):
                try:
                    child.terminate()
                except psutil.NoSuchProcess:
                    pass
            process.kill()
            process.wait(timeout=10)
        if sampler is not None:
            sampler.close()
        if app == 'rust':
            with suppress(BrokenPipeError):
                process.stdin.close()
            if events is not None:
                events.thread.join(1)
            process.stdout.close()
        if sampler is not None and sampler.samples:
            startup_end = started + result.get('startup_ms', 0) / 1000
            startup_samples = [s for s in sampler.samples if s[0] <= startup_end]
            result['startup_samples'] = len(startup_samples)
            result['startup_peak_private_bytes'] = max((s[1] for s in startup_samples if s[1]), default=None)
            result['startup_peak_scanner_private_bytes'] = max((s[2] for s in startup_samples if s[2]), default=None)
            if 'history_ready_ms' in result:
                history_end = started + result['history_ready_ms'] / 1000
                ready_end = max(history_end, startup_end)
                ready_samples = [s for s in sampler.samples if s[0] <= ready_end]
                history_samples = [s for s in ready_samples if startup_end < s[0] <= history_end]
                result['range_readiness_peak_private_bytes'] = max((s[1] for s in ready_samples if s[1]), default=None)
                result['background_history_peak_scanner_private_bytes'] = max((s[2] for s in history_samples if s[2]), default=None)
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
    main.evaluate('window.tokenMonitor.openDashboard()')
    with closing(target(DASHBOARD_PAGE)) as dashboard:
        wait_total(dashboard, 'dashHeroTokens', expected, process)
        measure_visible(result, workload, expected, idle_seconds,
                        lambda total, mark: wait_total(dashboard, 'dashHeroTokens', total, process))
        dashboard.evaluate('window.tokenMonitor.dashboard.close()')
    main.evaluate('window.tokenMonitor.close()')
    repeat_until(lambda: True if main.evaluate('document.hidden') else None, 'hidden main window', process)
    measure_hidden(result, idle_seconds)


def measure_visible(result, workload, expected, idle_seconds, wait_visible):
    paths, updates = workload
    codex, claude, claude_id = paths
    result['updates'] = []
    result['initial_tokens'] = expected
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
        visible = wait_visible(expected, mark)
        result['updates'].append({'source': source, 'tokens': expected, 'ms': round((visible - mark) * 1000)})
        time.sleep(0.25)
    result['update_interval'] = (update_start, time.perf_counter())


def measure_hidden(result, idle_seconds):
    time.sleep(3)
    idle_start = time.perf_counter()
    time.sleep(idle_seconds)
    result['idle_intervals'].append(('hidden', idle_start, time.perf_counter()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--app', choices=('electron', 'rust'), default='electron')
    parser.add_argument('--scanner', type=Path, help='Override the Tokscale executable (defaults to the adjacent portable copy)')
    parser.add_argument('--history', action='store_true',
                        help='Verify yesterday, this month and the last 30 days on Rust startup and live updates')
    parser.add_argument('--scale', choices=('small', 'large'), required=True)
    parser.add_argument('--starts', type=int, default=5)
    parser.add_argument('--updates', type=int, default=8)
    parser.add_argument('--idle-seconds', type=int, default=30)
    parser.add_argument('--live-runs', type=int, default=1)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.starts < 0 or args.updates < 0 or args.idle_seconds < 1 or args.live_runs < 1:
        parser.error('Use positive idle and live run counts, and zero or more starts and updates')
    if args.app == 'electron' and args.scanner is not None:
        parser.error('--scanner requires --app rust')
    if args.app == 'electron' and args.history:
        parser.error('--history requires --app rust')
    exe = args.exe.resolve(strict=True)
    if args.app == 'rust':
        scanner = (args.scanner or exe.with_name('tokscale.exe')).resolve(strict=True)
        artifact, digest_key = exe, 'app_exe_sha256'
    else:
        resources = exe.parent / 'resources'
        scanner, = (resources / 'app.asar.unpacked').rglob('tokscale.exe')
        artifact, digest_key = resources / 'app.asar', 'app_asar_sha256'
    with scanner.open('rb') as binary, artifact.open('rb') as app_file:
        scanner_digest = hashlib.file_digest(binary, 'sha256').hexdigest()
        app_digest = hashlib.file_digest(app_file, 'sha256').hexdigest()
    now = datetime.now().astimezone()
    calendar_date = now.date()
    history = fixture_history(args.scale, now) if args.history else None
    output = {'scale': args.scale, 'scanner_sha256': scanner_digest, digest_key: app_digest,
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
            result = run_app(exe, root, expected, workload, args.idle_seconds,
                             app=args.app, rust_scanner=scanner if args.scanner else None, history=history)
        except (OSError, RuntimeError, psutil.Error, subprocess.TimeoutExpired, websocket.WebSocketException) as error:
            record({'kind': 'failed', 'phase': kind, 'reason': type(error).__name__})
            print(f'{kind} run failed: {error}', flush=True)
            return False
        record({'kind': kind, **metadata, **result})
        return True

    with tempfile.TemporaryDirectory(prefix='token-monitor-baseline-') as directory:
        benchmark_root = Path(directory)
        roots = []
        for index in range(args.starts):
            root = benchmark_root / f'profile-{index + 1}'
            *paths, expected = write_fixture(root, args.scale)
            initialized = measure('fresh', root, expected)
            if initialized or args.app == 'electron':
                roots.append((root, expected))
        for root, expected in roots:
            metadata = {}
            if args.app == 'electron':
                metadata['anchor_present'] = (root / 'shared' / 'collector-anchor.json').exists()
            measure('warm', root, expected, **metadata)
        for index in range(args.live_runs if args.updates else 0):
            root = benchmark_root / f'live-{index + 1}'
            *paths, expected = write_fixture(root, args.scale)
            measure('live', root, expected, (paths, args.updates))


if __name__ == '__main__':
    main()
