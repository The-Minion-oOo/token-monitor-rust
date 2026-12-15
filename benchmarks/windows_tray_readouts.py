"""Replay tray readouts with generated Windows profiles and local usage."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
from queue import Empty
from shutil import copyfile
import tempfile
import time
from urllib.parse import urlsplit

import websocket

from windows_activity import run_app
from windows_baseline import (
    APP_PAGE, DevTools, RenderEvents, iso, json_lines, port_for_run, read_json,
    repeat_until, roots_and_settings, send_command,
)
from windows_cli_sources import gemini, qwen
from windows_model_pricing import fixture, settings
from windows_scheduled_exports import append_turn
from windows_session_search import SCANNER_SHA, digest


def write_quota(codex, used, reset_seconds):
    now = datetime.now().astimezone()
    json_lines(codex, [{
        'timestamp': iso(now), 'type': 'event_msg', 'payload': {
            'type': 'token_count', 'info': None, 'rate_limits': {
                'limit_id': 'codex',
                'primary': {'window_minutes': 300, 'used_percent': used,
                            'resets_at': int((now + timedelta(seconds=reset_seconds)).timestamp())},
                'secondary': {'window_minutes': 10080, 'used_percent': 20,
                              'resets_at': int((now + timedelta(days=2)).timestamp())},
            },
        },
    }], mode='a')


def wait_render(process, events, predicate, label, timeout=45):
    deadline = time.monotonic() + timeout
    observed = []
    while process.poll() is None:
        try:
            item = events.events.get(timeout=max(0, deadline - time.monotonic()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        _, event = item
        if event['event'] == 'trayreadouts':
            observed.append(event['rows'])
        if predicate(event):
            return event.get('rows')
    raise TimeoutError(f'{label}. Observed tray readouts: {observed}')


def check_rust(root, env, command, prior, yesterday, codex, scanner):
    config = root / 'usage/tray-layout.json'
    layout = {'period': 'today', 'tokens': True, 'cost': True, 'byTool': True, 'quota': True}
    config.write_text(json.dumps(layout), encoding='utf-8')
    before = ['Today · Codex · 140 tokens · $0.00124 USD',
              'Today · Claude Code · 260 tokens · $0.00176 USD']
    after = [before[0], 'Today · Claude Code · 520 tokens · $0.00352 USD']
    start_quota = 'Codex quota (local) · 5h 65% left · 7d 80% left'
    next_quota = 'Codex quota (local) · 5h 55% left · 7d 80% left'
    older_day = datetime.now().astimezone() - timedelta(days=5)
    older_codex = root / 'home/.codex/sessions' / older_day.strftime('%Y/%m/%d') / codex.name
    older_codex.parent.mkdir(parents=True)
    older_codex.touch()

    def rows(process, events, expected, label):
        return wait_render(process, events, lambda event: event.get('rows') == expected, label)

    def first(process):
        events = RenderEvents(process)
        initial = rows(process, events, [*before, start_quota], 'Initial per-tool tray values')
        send_command(process, 'hide')
        wait_render(process, events, lambda event: event['event'] == 'hidden', 'Hide window')
        rows(process, events, [*before, 'Codex quota (local) · 7d 80% left'], 'Expired five-hour window without a new turn')
        write_quota(older_codex, 45, 300)
        append_turn(prior)
        updated = rows(process, events, [*after, next_quota], 'Hidden tray update')
        offline_scanner = scanner.with_suffix('.offline')
        scanner.rename(offline_scanner)
        try:
            send_command(process, 'refresh')
            rows(process, events, [
                'Today · Codex · Usage unavailable · Cost unavailable',
                'Today · Claude Code · Usage unavailable · Cost unavailable', next_quota,
            ], 'A failed refresh must withhold old usage and keep independently fresh quota')
        finally:
            offline_scanner.rename(scanner)
        send_command(process, 'refresh')
        rows(process, events, updated, 'Usage returns after collection recovers')
        send_command(process, 'quit')
        process.wait(timeout=12)
        return initial, updated

    write_quota(codex, 35, 22)
    initial, updated = run_app(root, env, command, first, True)
    write_quota(codex, 45, 300)

    def reopen(expected):
        def collect(process):
            rows(process, RenderEvents(process), expected, 'Saved tray layout after restart')
            send_command(process, 'quit')
            process.wait(timeout=12)
            return expected
        return run_app(root, env, command, collect, True)

    reopened = reopen(updated)
    assert json.loads(config.read_text(encoding='utf-8')) == layout
    this_month_includes_yesterday = yesterday.month == datetime.now().month
    config.write_text(json.dumps({'period': 'month'}), encoding='utf-8')
    month = reopen(['This Month · 920 tokens · $0.00652 USD' if this_month_includes_yesterday
                    else 'This Month · 660 tokens · $0.00476 USD'])
    config.write_text(json.dumps({'period': 'allTime', 'tokens': False}), encoding='utf-8')
    lifetime = reopen(['All Time · $0.00652 USD'])

    mark = datetime.now().astimezone()
    gemini_home = root / 'home/.gemini'
    env['GEMINI_HOME'] = str(gemini_home)
    gemini(gemini_home, mark)
    qwen(root / 'home', mark)
    config.write_text(json.dumps({
        'period': 'today', 'tokens': True, 'cost': False, 'byTool': True, 'quota': True,
    }), encoding='utf-8')

    def collect_multi_tool(process):
        events = RenderEvents(process)
        prefixes = ('Today · Codex · 140 tokens', 'Today · Claude Code · 520 tokens',
                    'Today · Gemini CLI · ', 'Today · Qwen · ', 'Codex quota (local)')

        def enough_rows(event):
            rows = event.get('rows', [])
            return len(rows) == len(prefixes) and all(
                row.startswith(prefix) for row, prefix in zip(rows, prefixes)
            )

        values = wait_render(process, events, enough_rows, 'Four tools and quota in the same tray menu')
        send_command(process, 'quit')
        assert process.wait(timeout=12) == 0
        return values

    multi_tool = run_app(root, env, command, collect_multi_tool, True)
    return {'initialRows': initial, 'hiddenUpdateRows': updated, 'reopenedRows': reopened,
            'monthRows': month, 'allTimeRows': lifetime, 'expiredWindowWhileHidden': True,
            'resumedOldRolloutWhileHidden': True, 'withheldStaleUsageAndRecovered': True,
            'multiToolRows': multi_tool}


def check_javis(root, env, command, prior, url):
    def collect(process):
        def target():
            with suppress(OSError, ValueError):
                return next((page['webSocketDebuggerUrl'] for page in read_json(f'{url}/json/list')
                             if urlsplit(page['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)
        socket = repeat_until(target, 'Javis renderer', process)
        expression = '''(() => {
          if (typeof desktopSurfaceStats !== 'function' || !window.TokenMonitorTrayLayout) return null;
          const stats = desktopSurfaceStats();
          const today = stats?.periods?.today;
          if (!today) return null;
          const api = window.TokenMonitorTrayLayout;
          const items = ['tokens', 'cost'].map(style => ({
            ...api.createTrayLayoutItem(style), costFormat: 'full', costDecimals: 4,
          }));
          return { tokens: today.totalTokens, costUsd: today.costUsd,
            customText: api.resolveTrayLayout({version: api.VERSION, items}, stats).items.map(item => item.text),
            modes: [...document.getElementById('trayContentInput').options].map(option => option.value) };
        })()'''
        with closing(DevTools(socket)) as renderer:
            def observe(tokens, cost):
                def matching():
                    sample = renderer.evaluate(expression)
                    if sample and sample['tokens'] == tokens and abs(sample.get('costUsd', -1) - cost) < 1e-10:
                        assert sample['customText'][0] == str(tokens)
                        return sample
                return repeat_until(matching, f'Javis tray composer for {tokens} tokens', process, timeout=55)
            before = observe(400, 0.003)
            append_turn(prior)
            after = observe(660, 0.00476)
        for sample in (before, after):
            assert {'both', 'bothMonth', 'bothAll', 'barsSession', 'icon', 'custom'} <= set(sample['modes'])
        with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
            with suppress(OSError, websocket.WebSocketException):
                browser.call('Browser.close')
        process.wait(timeout=12)
        return {'initial': before, 'afterNewTurn': after}
    return run_app(root, env, command, collect, False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--reference-install', type=Path,
                        default=Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor')
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    install = args.reference_install.resolve(strict=True)
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    if digest(scanner) != args.scanner_sha256:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    rust = args.engine == 'rust'
    with tempfile.TemporaryDirectory(prefix='token-monitor-tray-') as folder:
        root = Path(folder)
        prior, yesterday = fixture(root)
        profile, env = roots_and_settings(root)
        settings(root, profile, rust)
        if rust:
            artifact = args.rust_exe.resolve(strict=True)
            codex, = (root / 'home/.codex/sessions').rglob('rollout-*.jsonl')
            scanner_copy = root / 'tokscale.exe'
            copyfile(scanner, scanner_copy)
            command = [str(artifact), '--benchmark', '--scanner', str(scanner_copy)]
            outcome = check_rust(root, env, command, prior, yesterday, codex, scanner_copy)
        else:
            artifact = install / 'resources/app.asar'
            port = port_for_run()
            command = [str(install / 'Token Monitor.exe'), f'--user-data-dir={profile}', '--no-first-run',
                       f'--remote-debugging-port={port}', '--remote-debugging-address=127.0.0.1',
                       '--proxy-server=http://127.0.0.1:1']
            outcome = check_javis(root, env, command, prior, f'http://127.0.0.1:{port}')
    result = {'engine': args.engine, 'scannerSha256': args.scanner_sha256, 'appSha256': digest(artifact), **outcome}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result), flush=True)


if __name__ == '__main__':
    main()
