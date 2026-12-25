"""Reconcile manual Windows exports against one synthetic pricing fixture."""

import argparse
from contextlib import closing, contextmanager, suppress
import csv
import ctypes
from ctypes import wintypes
from datetime import date, timedelta
import json
import math
import os
from pathlib import Path
from queue import Empty
import secrets
import tempfile
import time

import websocket

from windows_activity import run_app
from windows_baseline import RenderEvents, DevTools, port_for_run, read_json, roots_and_settings, send_command
from windows_collection import widget_url
from windows_model_pricing import check_retention, fixture, settings, wait_costs
from windows_session_search import SCANNER_SHA, digest

PERIODS = ('today', 'yesterday', 'week', 'last7', 'month', 'last30', 'allTime')
PRICED = ('today', 'month', 'allTime')


def amount_matches(left, right):
    if left is None or right is None:
        return left is right
    return math.isclose(left, right, abs_tol=1e-12)


def read_csv(path):
    checksum = path.read_bytes()
    assert checksum.startswith(b'\xef\xbb\xbf') and checksum.endswith(b'\r\n')
    with path.open(encoding='utf-8-sig', newline='') as stream:
        return list(csv.DictReader(stream))


def await_export(process, events, period, format_name, path, saved=True):
    request = json.dumps({'period': period, 'format': format_name, 'path': str(path)})
    send_command(process, f'export {request}')
    deadline = time.perf_counter() + 20
    try:
        while process.poll() is None and time.perf_counter() < deadline:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
            if isinstance(item, Exception):
                raise item
            _, event = item
            if event.get('event') == 'export':
                assert event['saved'] is saved, (period, format_name, event)
                return
    except Empty:
        pass
    raise TimeoutError(f'No export result for {period} in {format_name}')


@contextmanager
def hold_open(path):
    kernel = ctypes.WinDLL('kernel32', use_last_error=True)
    create_file = kernel.CreateFileW
    create_file.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
                            wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
    create_file.restype = wintypes.HANDLE
    close_handle = kernel.CloseHandle
    close_handle.argtypes = [wintypes.HANDLE]
    close_handle.restype = wintypes.BOOL
    generic_read, share_read, open_existing = 0x80000000, 1, 3
    handle = create_file(str(path), generic_read, share_read, None, open_existing, 0, None)
    if handle == wintypes.HANDLE(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        close_handle(handle)


def read_rust_range(folder, process, events, period, starts, ends, tokens, cost):
    csv_path = folder / f'{period}.csv'
    json_path = folder / f'{period}.json'
    await_export(process, events, period, 'csv', csv_path)
    await_export(process, events, period, 'json', json_path)
    doc = json.loads(json_path.read_text(encoding='utf-8'))
    assert set(doc) == {'schemaVersion', 'period', 'startDate', 'endDate', 'rows'}
    assert (doc['schemaVersion'], doc['period'], doc['startDate'], doc['endDate']) == (
        1, period, starts.isoformat() if starts else None, ends.isoformat() if ends else None,
    )
    lines = read_csv(csv_path)
    assert len(lines) == len(doc['rows'])
    for line, row in zip(lines, doc['rows']):
        assert set(row) == {'dimension', 'name', 'tool', 'date', 'tokens', 'costUsd', 'unpricedTokens'}
        assert all(line[k] == (row[k] or '') for k in ('dimension', 'name', 'tool', 'date'))
        assert line['period'] == period and line['start_date'] == (doc['startDate'] or '')
        assert line['end_date'] == (doc['endDate'] or '')
        assert int(line['tokens']) == row['tokens']
        assert amount_matches(float(line['cost_usd']) if line['cost_usd'] else None, row['costUsd'])
        assert (int(line['unpriced_tokens']) if line['unpriced_tokens'] else None) == row['unpricedTokens']
    summary, *details = doc['rows']
    assert summary['dimension'] == 'total' and summary['tokens'] == tokens
    assert amount_matches(summary['costUsd'], cost), (period, summary['costUsd'], cost)
    tools = {row['name']: row['tokens'] for row in details if row['dimension'] == 'tool'}
    models = {row['name']: row['tokens'] for row in details if row['dimension'] == 'model'}
    assert sum(tools.values()) == tokens
    if starts:
        days = [row for row in details if row['dimension'] == 'day']
        assert len(days) == 2 * ((ends - starts).days + 1)
        assert sum(row['tokens'] for row in days) == tokens
    return {'tokens': tokens, 'costUsd': summary['costUsd'], 'tools': tools, 'models': models,
            'csvMatchedJson': True}


def rust_outcome(root, process, port, secret, prior, yesterday):
    now = date.today()
    in_month = yesterday.month == now.month
    expected = wait_costs(process, port, secret, in_month)
    # With a Hub the week starts on Monday, so that every device counts the same days.
    week_start = now - timedelta(days=now.weekday())
    bounds = {
        'today': (now, now, 400),
        'yesterday': (yesterday, yesterday, 260),
        'week': (week_start, now, 400 if week_start == now else 660),
        'last7': (now - timedelta(days=6), now, 660),
        'month': (now.replace(day=1), now, 660 if in_month else 400),
        'last30': (now - timedelta(days=29), now, 660),
        'allTime': (None, None, 660),
    }
    events = RenderEvents(process)
    exports = root / 'exports'
    results = {
        period: read_rust_range(exports, process, events, period, *bounds[period],
                                expected.get(period, {}).get('costUsd'))
        for period in PERIODS
    }
    for period in PRICED:
        assert results[period]['models'] == expected[period]['models']
    destination = exports / 'retry.csv'
    sentinel = b'original contents\r\n'
    destination.write_bytes(sentinel)
    with hold_open(destination):
        await_export(process, events, 'today', 'csv', destination, saved=False)
        assert destination.read_bytes() == sentinel and not list(exports.glob('.token-monitor-*.tmp'))
    await_export(process, events, 'today', 'csv', destination)
    assert destination.read_bytes() == (exports / 'today.csv').read_bytes()
    check_retention(process, port, secret, prior, yesterday)
    retained = exports / 'retained'
    retained.mkdir()
    period = 'month' if in_month else 'last30'
    archived = read_rust_range(retained, process, events, period, *bounds[period], None)
    current = read_rust_range(retained, process, events, 'allTime', None, None, 400, 0.003)
    send_command(process, 'quit')
    return {'periods': results, 'lockedDestinationUnchanged': True, 'overwriteAfterUnlock': True,
            'afterLogRemoval': {'retained': archived, 'allTime': current}}


def javis_outcome(folder, process, url, port, secret, yesterday):
    expected = wait_costs(process, port, secret, yesterday.month == date.today().month)
    with closing(DevTools(widget_url(url, process))) as widget:
        identity = widget.evaluate('window.tokenMonitor.getSettings().then(s => s.deviceId)')
        assert identity == 'benchmark-windows'
        widget.evaluate("""(() => {
            globalThis.exportResult = null;
            window.tokenMonitor.exportNow().then(result => { globalThis.exportResult = result; });
            return true;
        })()""")
        print(f'Javis PID {process.pid}. Choose this isolated folder in the dialog: {folder}', flush=True)
        deadline = time.monotonic() + 150
        result = None
        while time.monotonic() < deadline and process.poll() is None and result is None:
            time.sleep(0.25)
            result = widget.evaluate('globalThis.exportResult')
        assert result and result['ok'] and Path(result['dir']).resolve() == folder.resolve(), result
    data = json.loads((folder / 'token-monitor-export.json').read_text(encoding='utf-8'))
    csv_rows = read_csv(folder / 'token-monitor-snapshot.csv')
    observed = {}
    for period in PRICED:
        doc = data['snapshot'][period]
        reference = expected[period]
        assert doc['totalTokens'] == reference['totalTokens']
        assert amount_matches(doc['costUsd'], reference['costUsd'])
        tools = {row['name']: int(row['tokens']) for row in csv_rows
                 if row['period'] == period and row['dimension'] == 'tool'}
        models = {row['name']: int(row['tokens']) for row in csv_rows
                  if row['period'] == period and row['dimension'] == 'model'}
        assert models == reference['models']
        assert tools == doc['clients'] and sum(tools.values()) == doc['totalTokens']
        cost = sum(float(row['cost_usd']) for row in csv_rows
                   if row['period'] == period and row['dimension'] == 'tool')
        assert amount_matches(cost, doc['costUsd'])
        observed[period] = {'tokens': doc['totalTokens'], 'costUsd': doc['costUsd'], 'tools': tools,
                            'models': models, 'csvMatchedJson': True}
    daily = next(row for row in data['daily'] if row['date'] == yesterday.isoformat())
    daily_csv = [row for row in read_csv(folder / 'token-monitor-daily.csv')
                 if row['date'] == yesterday.isoformat()]
    assert sum(int(row['tokens']) for row in daily_csv) == daily['tokens'] == 260
    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    return {'periods': observed, 'yesterdayDailyTokens': daily['tokens']}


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-export-') as folder:
        root = Path(folder)
        prior, yesterday = fixture(root)
        profile, env = roots_and_settings(root)
        settings(root, profile, rust)
        exports = root / 'exports'
        exports.mkdir()
        port = port_for_run()
        secret = secrets.token_urlsafe(32)
        if rust:
            env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
            command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
                       '--hub-bind', f'127.0.0.1:{port}']
        else:
            path = profile / 'settings.json'
            saved = json.loads(path.read_text(encoding='utf-8'))
            saved.update(hubMode='host', hubHostPort=port, hubHostSecret=secret,
                         exportDir=str(exports), exportAutoEnabled=False)
            path.write_text(json.dumps(saved), encoding='utf-8')
            debug = port_for_run()
            url = f'http://127.0.0.1:{debug}'
            command = [str(exe), f'--user-data-dir={profile}', '--no-first-run',
                       f'--remote-debugging-port={debug}', '--remote-debugging-address=127.0.0.1']

        def collect(process):
            if rust:
                outcome = rust_outcome(root, process, port, secret, prior, yesterday)
            else:
                outcome = javis_outcome(exports, process, url, port, secret, yesterday)
            process.wait(timeout=12)
            return outcome

        outcome = run_app(root, env, command, collect, rust)
    result = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact),
              **outcome}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result), flush=True)


if __name__ == '__main__':
    main()
