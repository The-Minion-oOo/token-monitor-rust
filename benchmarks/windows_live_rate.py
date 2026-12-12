"""Compare the Windows live rate on the same isolated, timed usage logs."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
from queue import Empty
import tempfile
import time
from urllib.parse import urlsplit

import websocket

from windows_activity import run_app
from windows_baseline import (
    APP_PAGE, DevTools, RenderEvents, claude_turn, codex_turn, iso, json_lines,
    port_for_run, read_json, repeat_until, roots_and_settings, send_command, wait_total,
    write_fixture,
)
from windows_session_search import SCANNER_SHA, digest


def fixture(root):
    codex, claude, claude_id, initial_total = write_fixture(root, 'small')
    first = json.loads(codex.read_text(encoding='utf-8').splitlines()[-1])
    stamp = datetime.fromisoformat(first['timestamp'])
    codex_next = codex_turn(stamp + timedelta(seconds=2), 2)
    user_time = stamp + timedelta(seconds=5)
    assistant = claude_turn(user_time + timedelta(seconds=4), claude_id, 2)
    user = {'type': 'user', 'timestamp': iso(user_time), 'sessionId': claude_id,
            'message': {'role': 'user', 'content': 'Synthetic request.'}}
    return codex, claude, initial_total, codex_next, [user, assistant]


def enable_rate(root, profile):
    settings_file = profile / 'settings.json'
    settings = json.loads(settings_file.read_text(encoding='utf-8'))
    settings['showLiveTokenRate'] = True
    settings_file.write_text(json.dumps(settings), encoding='utf-8')
    state = root / 'usage'
    state.mkdir(exist_ok=True)
    layout = {'order': ['summary', 'models', 'trends', 'activity'],
              'hidden': [False, False, False, True], 'defaultRange': 'today', 'showLiveRate': True}
    (state / 'home-layout.json').write_text(json.dumps(layout), encoding='utf-8')


def rust_rates(process, exercise, initial_total):
    events = RenderEvents(process)

    def wait_rate(active, expected=None):
        deadline = time.perf_counter() + 30
        try:
            while time.perf_counter() < deadline:
                item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
                if isinstance(item, Exception):
                    raise item
                received, event = item
                if event['event'] != 'liverate':
                    continue
                if event['active'] != active:
                    raise ValueError(f'Unexpected Rust rate state: {event}')
                reading = event['speed'], event['burn']
                if expected is not None and reading != expected:
                    raise ValueError(f'Expected Rust rates {expected}, saw {reading}')
                return received, reading
        except Empty:
            pass
        raise TimeoutError(f'Rust did not show the expected rate state: {active}')

    pending = {'liverate', 'ratescan', 'render'}
    deadline = time.perf_counter() + 30
    while pending:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty as error:
            raise TimeoutError(f'Rust did not finish startup checks: {pending}') from error
        if isinstance(item, Exception):
            raise item
        _, event = item
        name = event['event']
        if name in ('liverate', 'ratescan'):
            if event['active']:
                raise ValueError(f'Rust showed activity from existing logs on startup: {event}')
            pending.discard(name)
        elif name == 'render' and event['tokens'] == initial_total:
            pending.discard(name)
    result = exercise(wait_rate) if exercise else {}
    send_command(process, 'quit')
    process.wait(timeout=10)
    return result


def javis_rates(process, port, exercise, initial_total):
    url = f'http://127.0.0.1:{port}'

    def target():
        try:
            pages = read_json(f'{url}/json/list')
        except (OSError, ValueError):
            return None
        return next((p['webSocketDebuggerUrl'] for p in pages
                     if urlsplit(p['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)

    with closing(DevTools(repeat_until(target, 'Javis widget', process))) as widget:
        repeat_until(lambda: widget.evaluate('Boolean(window.tokenMonitor?.onLiveTokenRatePush)') or None,
                     'Javis live rate API', process)
        identity = widget.evaluate('window.tokenMonitor.getSettings().then(s => s.deviceId)')
        if identity != 'benchmark-windows':
            raise RuntimeError('Javis did not open the isolated benchmark profile')
        widget.evaluate('''(() => {
            window.__fixtureActiveRates = [];
            window.tokenMonitor.onLiveTokenRatePush(reading => {
                window.__fixtureLiveRate = reading.sample;
                const row = reading.sample;
                if (row && !row.idle && row.speed != null && row.burn != null) {
                    const values = [row.speed, row.burn];
                    const last = window.__fixtureActiveRates.at(-1);
                    if (!last || last[0] !== values[0] || last[1] !== values[1]) {
                        window.__fixtureActiveRates.push(values);
                    }
                }
            });
        })()''')
        wait_total(widget, 'totalTokens', initial_total, process)
        started = widget.evaluate('window.__fixtureActiveRates.splice(0)')
        widget.evaluate('window.tokenMonitor.getStats({force: true, feedback: true}).then(() => true)')
        wait_total(widget, 'totalTokens', initial_total, process)

        def current():
            return widget.evaluate('''(() => {
                const node = document.getElementById('liveTokenRate');
                if (!node?.getClientRects().length || document.hidden) return null;
                return {idle: node.classList.contains('is-idle'), sample: window.__fixtureLiveRate ?? null};
            })()''')

        def wait_rate(active, expected=None):
            def match():
                state = current()
                if state is None or state['idle'] == active:
                    return None
                if not active:
                    return time.perf_counter(), (0, 0)
                sample = state['sample']
                if not sample or sample['idle']:
                    return None
                reading = sample['speed'], sample['burn']
                if reading != expected:
                    raise ValueError(f'Expected Javis rates {expected}, saw {reading}')
                return time.perf_counter(), reading

            return repeat_until(match, f'Javis active rate = {active}', process, timeout=25)

        wait_rate(False)
        refreshed = widget.evaluate('window.__fixtureActiveRates.splice(0)')
        if exercise and (started or refreshed):
            raise ValueError('Javis showed activity from existing logs on startup')
        result = exercise(wait_rate) if exercise else {
            'activityAtStartup': started,
            'activityDuringStartupRefresh': refreshed,
        }

    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    process.wait(timeout=12)
    return result


def replay(codex, claude, codex_next, claude_next, wait_rate):
    json_lines(codex, [codex_next], mode='a')
    codex_active, codex_values = wait_rate(True, (20, 4200))
    time.sleep(3)
    json_lines(codex, [codex_next], mode='a')
    codex_idle, _ = wait_rate(False)
    json_lines(claude, claude_next, mode='a')
    claude_active, claude_values = wait_rate(True, (15, 3150))
    claude_idle, _ = wait_rate(False)
    idle_seconds = [round(codex_idle - codex_active, 3), round(claude_idle - claude_active, 3)]
    if any(not 7.5 <= elapsed <= 10 for elapsed in idle_seconds):
        raise ValueError(f'Expected idle near eight seconds, saw {idle_seconds}')
    return {'codex': codex_values, 'claude': claude_values, 'idleSeconds': idle_seconds}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    install = Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != SCANNER_SHA:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    rust = args.engine == 'rust'
    exe = args.rust_exe.resolve(strict=True) if rust else install / 'Token Monitor.exe'
    with tempfile.TemporaryDirectory(prefix='token-monitor-live-rate-') as folder:
        root = Path(folder)
        codex, claude, total, codex_next, claude_next = fixture(root)
        profile, env = roots_and_settings(root)
        enable_rate(root, profile)

        def run(exercise, expected):
            if rust:
                command = [str(exe), '--benchmark', '--scanner', str(scanner)]
                return run_app(root, env, command, lambda process: rust_rates(process, exercise, expected), True)
            port = port_for_run()
            command = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
                       '--remote-debugging-address=127.0.0.1', '--no-first-run',
                       '--disable-backgrounding-occluded-windows']
            return run_app(root, env, command,
                           lambda process: javis_rates(process, port, exercise, expected), False)

        result = run(lambda wait_rate: replay(codex, claude, codex_next, claude_next, wait_rate), total)
        restart = run(None, total + 140 + 210)
    artifact = exe if rust else install / 'resources/app.asar'
    output = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact),
              **result, 'restart': {'settledIdle': True, **restart}}
    args.output.write_text(json.dumps(output, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(output), flush=True)


if __name__ == '__main__':
    main()
