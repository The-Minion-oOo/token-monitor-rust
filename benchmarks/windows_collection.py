"""Check extra sources, cadence, and deleted logs on the two Windows apps."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
from queue import Empty
import secrets
import tempfile
import time
from urllib.parse import urlsplit

import websocket

from windows_activity import run_app
from windows_baseline import (
    APP_PAGE, DevTools, RenderEvents, claude_turn, codex_turn, iso, json_lines,
    port_for_run, read_json, repeat_until, roots_and_settings, send_command, write_fixture,
)
from windows_model_pricing import fetch, periods
from windows_session_search import SCANNER_SHA, digest


def fixture(root):
    write_fixture(root, 'small')
    mark = datetime.now().astimezone().replace(microsecond=0)
    project = str(root / 'project')
    codex_id = '160d515a-695c-4e96-9436-afce39499d99'
    claude_id = 'ef65b369-9077-49d1-9479-754641479542'
    earlier_id = '9017159b-8567-440a-ab55-7343333ff47f'
    codex = root / 'extra-codex/logs'
    claude = root / 'extra-claude'
    rollout = codex / f'rollout-{mark:%Y-%m-%dT%H-%M-%S}-{codex_id}.jsonl'
    json_lines(rollout, [
        {'timestamp': iso(mark), 'type': 'session_meta', 'payload': {
            'id': codex_id, 'timestamp': iso(mark), 'cwd': project, 'originator': 'codex_cli_rs',
        }},
        {'timestamp': iso(mark), 'type': 'turn_context', 'payload': {'model': 'gpt-5.4', 'cwd': project}},
        codex_turn(mark, 1),
    ])
    json_lines(claude / f'{claude_id}.jsonl', [claude_turn(mark, claude_id, 1)])
    earlier = (mark - timedelta(days=1)).replace(hour=12, minute=0, second=0)
    earlier_log = claude / f'{earlier_id}.jsonl'
    json_lines(earlier_log, [claude_turn(earlier, earlier_id, 1)])
    extra = {'codex': [str(codex.parent), str(codex), str(codex.parent)],
             'claude': [str(claude)]}
    return extra, rollout, mark, earlier_log, earlier.date().isoformat()


def save_settings(root, profile, rust, extra, preserve, interval, port, secret):
    if rust:
        settings = root / 'usage/collection.json'
        settings.parent.mkdir(exist_ok=True)
        settings.write_text(json.dumps({
            'extra_roots': extra, 'preserve_deleted': preserve,
            'cadence': 'smart' if interval == 'smart' else 'every5_minutes' if interval else 'live',
        }), encoding='utf-8')
    else:
        settings = profile / 'settings.json'
        data = json.loads(settings.read_text(encoding='utf-8'))
        data.update(customScanPaths=extra, sessionUsageArchiveEnabled=preserve, historyEnabled=True,
                    collectionMode='interval' if interval else 'live', collectionIntervalMs=300000,
                    hubMode='host', hubHostPort=port, hubHostSecret=secret)
        settings.write_text(json.dumps(data), encoding='utf-8')


def widget_url(url, process):
    def target():
        try:
            pages = read_json(f'{url}/json/list')
        except (OSError, ValueError):
            return None
        return next((page['webSocketDebuggerUrl'] for page in pages
                     if urlsplit(page['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)

    return repeat_until(target, 'Javis widget', process)


def today_tokens(port, secret):
    return periods(port, secret).get('today', {}).get('totalTokens')


def verify_today(process, port, secret, expected):
    def ready():
        actual = today_tokens(port, secret)
        return actual if actual == expected else None

    return repeat_until(ready, f'{expected} Today tokens', process, timeout=45)


def history_tokens(process, rust, widget, day, expected):
    if rust:
        events = RenderEvents(process)
        send_command(process, 'activity')
        deadline = time.monotonic() + 35
        while time.monotonic() < deadline:
            try:
                item = events.events.get(timeout=max(0, deadline - time.monotonic()))
            except Empty:
                break
            if isinstance(item, Exception):
                raise item
            _, event = item
            if event.get('event') == 'activity':
                actual = sum(dict(event['active']).get(day, []))
                if actual == expected:
                    return actual
        raise TimeoutError(f'Rust activity did not show {expected} tokens for the fixture day')

    def ready():
        actual = widget.evaluate(f'''(async () => {{
            const history = await window.tokenMonitor.getDashboardHistory();
            if (!history?.daily?.length) return null;
            return history.daily.find(day => day.date === {json.dumps(day)})?.tokens ?? 0;
        }})()''')
        return actual if actual == expected else None

    return repeat_until(ready, f'Javis activity reports {expected} tokens for the fixture day',
                        process, timeout=40)


def replay(root, exe, scanner, rust):
    extra, rollout, mark, earlier_log, prior_day = fixture(root)
    profile, env = roots_and_settings(root)
    port = port_for_run()
    secret = secrets.token_urlsafe(32)
    debug = port_for_run()
    url = f'http://127.0.0.1:{debug}'
    if rust:
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
                   '--hub-bind', f'127.0.0.1:{port}']
    else:
        command = [str(exe), f'--user-data-dir={profile}', '--no-first-run',
                   f'--remote-debugging-port={debug}', '--remote-debugging-address=127.0.0.1']

    def stage(paths, preserve, expected_today, expected_past=None, test_interval=False):
        save_settings(root, profile, rust, paths, preserve, test_interval, port, secret)

        def collect(process, widget):
            result = {'today': verify_today(process, port, secret, expected_today)}
            if expected_past is not None:
                result['yesterdayActivity'] = history_tokens(process, rust, widget, prior_day, expected_past)
            if test_interval:
                now = datetime.now().astimezone().replace(microsecond=0)
                assert now.date() == mark.date()
                json_lines(rollout, [codex_turn(now, 2)], mode='a')
                until = time.monotonic() + 5
                while time.monotonic() < until:
                    assert today_tokens(port, secret) == expected_today, 'An interval profile collected early'
                    time.sleep(0.2)
                if rust:
                    send_command(process, 'refresh')
                else:
                    widget.evaluate("document.getElementById('refreshButton').click()")
                result['afterManualRefresh'] = verify_today(process, port, secret, expected_today + 140)
            return result

        def run(process):
            if rust:
                result = collect(process, None)
                send_command(process, 'quit')
            else:
                with closing(DevTools(widget_url(url, process))) as widget:
                    settings = widget.evaluate('''window.tokenMonitor.getSettings().then(s => ({
                        id: s.deviceId, preserve: s.sessionUsageArchiveEnabled, mode: s.collectionMode,
                    }))''')
                    if settings != {'id': 'benchmark-windows', 'preserve': preserve,
                                    'mode': 'interval' if test_interval else 'live'}:
                        raise RuntimeError('Javis did not open the isolated profile')
                    result = collect(process, widget)
                with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
                    with suppress(OSError, websocket.WebSocketException):
                        browser.call('Browser.close')
            process.wait(timeout=12)
            return result

        return run_app(root, env, command, run, rust)

    def check(label, *args, **kwargs):
        result = stage(*args, **kwargs)
        print(f'{label}: {result}', flush=True)
        return result

    base = check('Default folders', {}, True, 350)
    restored = check('Extra and overlapping folders', extra, True, 700, 210, test_interval=True)
    earlier_log.unlink()
    retained = check('Deleted log after restart', extra, True, 840, 210)
    unretained = check('Retention off after restart', extra, False, 840, 0 if rust else 210)
    removed = check('Extra folders removed', {}, False, 350, 0)
    return {'defaultFolders': base, 'extraAndOverlappingFolders': restored,
            'retentionOnAfterDeletion': retained, 'retentionOffAfterDeletion': unretained,
            'extraFoldersRemoved': removed}


def smart_replay(root, exe, scanner):
    extra, rollout, mark, _, _ = fixture(root)
    profile, env = roots_and_settings(root)
    port = port_for_run()
    secret = secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    save_settings(root, profile, True, extra, True, 'smart', port, secret)
    command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
               '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        verify_today(process, port, secret, 700)
        send_command(process, 'hide')
        now = datetime.now().astimezone()
        assert now.date() == mark.date()
        started = time.monotonic()
        json_lines(rollout, [codex_turn(now, 2)], mode='a')

        def sample():
            reply = fetch(port, secret, '/api/stats')
            return reply.get('stats', reply)

        time.sleep(6)
        before = sample()
        assert before['periods']['today']['totalTokens'] == 700
        assert before['staleAfterMs'] == 660000 and not before['devices'][0]['stale']
        print('Smart kept 700 tokens after the file grew. Waiting for the ten-minute check.', flush=True)

        def updated():
            stats = sample()
            return stats if stats.get('periods', {}).get('today', {}).get('totalTokens') == 840 else None

        # Stay clear of the large replay while collection is waiting for its timer.
        time.sleep(max(0, 580 - (time.monotonic() - started)))
        after = repeat_until(updated, '840 tokens at the Smart interval', process, timeout=50)
        seconds = round(time.monotonic() - started, 2)
        assert 580 <= seconds <= 630 and not after['devices'][0]['stale']
        send_command(process, 'quit')
        process.wait(timeout=12)
        print(f'Smart collected 840 tokens after {seconds:.2f} seconds.', flush=True)
        return {'before': 700, 'after': 840, 'secondsFromWrite': seconds,
                'hubStaleAfterMs': after['staleAfterMs'], 'hubStale': after['devices'][0]['stale']}

    return run_app(root, env, command, collect, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--smart', action='store_true', help='Observe a real ten-minute Smart check on Rust')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.smart and args.engine != 'rust':
        parser.error('--smart requires the Rust app')
    install = Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != SCANNER_SHA:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    rust = args.engine == 'rust'
    exe = args.rust_exe.resolve(strict=True) if rust else install / 'Token Monitor.exe'
    artifact = exe if rust else install / 'resources/app.asar'
    with tempfile.TemporaryDirectory(prefix='token-monitor-collection-') as folder:
        root = Path(folder)
        outcome = {'smart': smart_replay(root, exe, scanner)} if args.smart else replay(root, exe, scanner, rust)
    result = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact),
              **outcome}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
