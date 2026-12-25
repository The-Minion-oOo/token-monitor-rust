"""Compare the scheduled Windows exports with the same priced log fixture."""

import argparse
from contextlib import closing, suppress
from datetime import date, datetime
import json
import os
from pathlib import Path
from queue import Empty
import secrets
import tempfile
import time
import uuid

import websocket

from windows_activity import run_app
from windows_baseline import (
    DevTools, RenderEvents, iso, json_lines, port_for_run, read_json, repeat_until,
    roots_and_settings, send_command,
)
from windows_exports import amount_matches, await_export, hold_open, read_csv
from windows_model_pricing import fixture, periods, settings, wait_costs
from windows_session_search import SCANNER_SHA, digest


def metric(payload, expected_tokens, expected_cost):
    assert payload['tokens'] == expected_tokens
    assert amount_matches(payload['costUsd'], expected_cost)
    return payload


def exported(folder, rust):
    json_path, csv_path = (
        (folder / 'token-monitor-today.json', folder / 'token-monitor-today.csv') if rust else
        (folder / 'token-monitor-export.json', folder / 'token-monitor-snapshot.csv')
    )
    data = json.loads(json_path.read_text(encoding='utf-8'))
    csv = read_csv(csv_path)
    if rust:
        summary = data['rows'][0]
        assert summary['dimension'] == 'total'
        assert int(csv[0]['tokens']) == summary['tokens']
        assert amount_matches(float(csv[0]['cost_usd']), summary['costUsd'])
        payload = {'tokens': summary['tokens'], 'costUsd': summary['costUsd']}
    else:
        summary = data['snapshot']['today']
        tools = [row for row in csv if row['period'] == 'today' and row['dimension'] == 'tool']
        assert sum(int(row['tokens']) for row in tools) == summary['totalTokens']
        assert amount_matches(sum(float(row['cost_usd']) for row in tools), summary['costUsd'])
        payload = {'tokens': summary['totalTokens'], 'costUsd': summary['costUsd']}
    return payload, (csv_path, json_path)


def wait_for_files(process, folder, rust, tokens, cost):
    def ready():
        try:
            data, _ = exported(folder, rust)
            return data if data['tokens'] == tokens and amount_matches(data['costUsd'], cost) else None
        except (OSError, ValueError, KeyError, IndexError, AssertionError):
            return None

    return repeat_until(ready, f'scheduled files with {tokens} tokens', process, timeout=75)


def wait_event(process, events, expected, timeout=55):
    end = time.perf_counter() + timeout
    try:
        while process.poll() is None and time.perf_counter() < end:
            item = events.events.get(timeout=max(0, end - time.perf_counter()))
            if isinstance(item, Exception):
                raise item
            _, event = item
            if event['event'] == 'scheduledexport':
                assert event['outcome'] == expected, (expected, event)
                return
    except Empty:
        pass
    raise TimeoutError(f'Scheduled export did not report {expected!r}')


def file_state(paths):
    return [(path.stat().st_mtime_ns, digest(path)) for path in paths]


def append_turn(prior):
    today, = (path for path in prior.parent.glob('*.jsonl') if path != prior)
    row = json.loads(today.read_text(encoding='utf-8').splitlines()[-1])
    row.update(timestamp=iso(datetime.now().astimezone()),
               uuid=str(uuid.uuid5(uuid.NAMESPACE_URL, 'scheduled-export/new-turn')))
    row['message']['id'] += '-scheduled'
    json_lines(today, [row], mode='a')


def verify_latest(process, port, secret):
    def current():
        snapshot = periods(port, secret).get('today', {})
        if snapshot.get('totalTokens') == 660 and amount_matches(snapshot.get('costUsd'), 0.00476):
            return snapshot
        return None

    return repeat_until(current, 'current Windows totals after the next turn', process, timeout=35)


def rust_outcome(root, env, command, out, port, secret, prior, yesterday):
    def first_run(process):
        events = RenderEvents(process)
        wait_costs(process, port, secret, yesterday.month == date.today().month)
        wait_event(process, events, 'updated')
        initial, paths = exported(out, True)
        metric(initial, 400, 0.003)
        stamps = file_state(paths)
        for format_name, expected in zip(('csv', 'json'), paths):
            destination = root / f'manual.{format_name}'
            await_export(process, events, 'today', format_name, destination)
            assert destination.read_bytes() == expected.read_bytes()
        send_command(process, 'hide')
        wait_event(process, events, 'unchanged')
        assert file_state(paths) == stamps
        print('Rust saved both formats, matched manual bytes, and skipped an idle tick while hidden.', flush=True)
        send_command(process, 'quit')
        process.wait(timeout=12)
        return initial, paths, stamps

    initial, paths, stamps = run_app(root, env, command, first_run, True)

    def second_run(process):
        events = RenderEvents(process)
        wait_costs(process, port, secret, yesterday.month == date.today().month)
        wait_event(process, events, 'unchanged')
        assert file_state(paths) == stamps
        send_command(process, 'hide')
        print('Rust resumed the saved schedule and kept both existing modification times.', flush=True)
        with hold_open(paths[0]):
            append_turn(prior)
            verify_latest(process, port, secret)
            wait_event(process, events, 'failed')
            assert file_state(paths) == stamps
        with hold_open(paths[1]):
            wait_event(process, events, 'failed')
            assert file_state(paths) == stamps
        print('Rust reported separate CSV and JSON locks and left both existing files intact.', flush=True)
        wait_event(process, events, 'updated')
        after, _ = exported(out, True)
        metric(after, 660, 0.00476)
        assert all(new[0] > old[0] for new, old in zip(file_state(paths), stamps))
        assert not list(out.glob('.token-monitor-*.tmp'))
        send_command(process, 'quit')
        process.wait(timeout=12)
        return after

    after = run_app(root, env, command, second_run, True)
    schedule = root / 'usage/export-schedule.json'
    saved = json.loads(schedule.read_text(encoding='utf-8'))
    schedule.write_text(json.dumps({**saved, 'period': 'all'}), encoding='utf-8')

    def third_run(process):
        events = RenderEvents(process)
        wait_event(process, events, 'updated')
        together, files = exported(out, False)
        metric(together, 660, 0.00476)
        daily = read_csv(out / 'token-monitor-daily.csv')
        models = read_csv(out / 'token-monitor-daily-models.csv')
        assert sum(int(row['tokens']) for row in daily) == 920
        assert sum(int(row['total_tokens']) for row in models) == 920
        stamps = file_state(files)
        wait_event(process, events, 'unchanged')
        assert file_state(files) == stamps
        send_command(process, 'quit')
        process.wait(timeout=12)
        return together

    together = run_app(root, env, command, third_run, True)
    return {'initial': initial, 'afterNewTurn': after, 'allRangesTogether': together,
            'manualBytesMatched': True,
            'idleTickUnchangedWhileHidden': True, 'restartKeptFileStamps': True,
            'csvLockReported': True, 'jsonLockReported': True, 'failedWritesKeptBothFiles': True,
            'retrySucceededWhileHidden': True}


def javis_outcome(root, env, command, out, url, prior):
    def stop(process):
        with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
            with suppress(OSError, websocket.WebSocketException):
                browser.call('Browser.close')
        process.wait(timeout=12)

    def first_run(process):
        initial = wait_for_files(process, out, False, 400, 0.003)
        _, paths = exported(out, False)
        stamps = file_state(paths)
        stop(process)
        return initial, paths, stamps

    initial, paths, stamps = run_app(root, env, command, first_run, False)

    def second_run(process):
        def rewritten():
            try:
                payload, _ = exported(out, False)
            except (OSError, ValueError, KeyError, IndexError, AssertionError):
                return None
            current = file_state(paths)
            if all(new[0] > old[0] for new, old in zip(current, stamps)) and payload == initial:
                return True
            return None

        repeat_until(rewritten, 'Javis scheduled files rewritten after restart', process, timeout=75)
        print('Javis resumed the saved schedule and rewrote the matching report on startup.', flush=True)
        # Javis tests its export interval on usage publications. Make the next
        # new turn arrive after that interval has elapsed.
        time.sleep(31)
        append_turn(prior)
        after = wait_for_files(process, out, False, 660, 0.00476)
        stop(process)
        return after

    after = run_app(root, env, command, second_run, False)
    return {'initial': initial, 'afterNewTurn': after, 'restartRewroteFiles': True}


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
    artifact = exe if rust else install / 'resources/app.asar'
    with tempfile.TemporaryDirectory(prefix='token-monitor-scheduled-') as folder:
        root = Path(folder)
        prior, yesterday = fixture(root)
        profile, env = roots_and_settings(root)
        settings(root, profile, rust)
        out = root / 'exports'
        out.mkdir()
        if rust:
            port = port_for_run()
            secret = secrets.token_urlsafe(32)
            (root / 'usage/export-schedule.json').write_text(json.dumps({
                'enabled': True, 'folder': str(out), 'period': 'today', 'interval': 'thirty_seconds',
            }), encoding='utf-8')
            env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
            command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
                       '--hub-bind', f'127.0.0.1:{port}']
            outcome = rust_outcome(root, env, command, out, port, secret, prior, yesterday)
        else:
            path = profile / 'settings.json'
            saved = json.loads(path.read_text(encoding='utf-8'))
            saved.update(exportDir=str(out), exportAutoEnabled=True, exportIntervalMs=30000)
            path.write_text(json.dumps(saved), encoding='utf-8')
            debug = port_for_run()
            url = f'http://127.0.0.1:{debug}'
            command = [str(exe), f'--user-data-dir={profile}', '--no-first-run',
                       f'--remote-debugging-port={debug}', '--remote-debugging-address=127.0.0.1']
            outcome = javis_outcome(root, env, command, out, url, prior)
    result = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact),
              **outcome}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result), flush=True)


if __name__ == '__main__':
    main()
