"""Check Windows daily model totals and weekly ranges on the same fixture."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, time as clock_time, timedelta
import json
import os
from pathlib import Path
from queue import Empty
import tempfile
import time
from urllib.parse import urlsplit
import uuid

import websocket

from windows_activity import run_app
from windows_baseline import (
    APP_PAGE, DevTools, RenderEvents, claude_turn, codex_turn, iso, json_lines, port_for_run,
    read_json, repeat_until, roots_and_settings, send_command,
)
from windows_session_search import SCANNER_SHA, digest


def write_fixture(root, now):
    daily = {}
    today = now.date()
    for age in range(30):
        day = today - timedelta(days=age)
        daily[day.isoformat()] = models = {}
        if age % 6 == 4:
            continue
        stamp = (datetime.combine(day, clock_time(12)).astimezone() if age else
                 max(datetime.combine(today, clock_time()).astimezone(), now - timedelta(minutes=2)))
        workspace = str(root / 'model-trends')
        codex_id = str(uuid.uuid5(uuid.NAMESPACE_URL, f'token-monitor-model-trends/codex/{age}'))
        claude_id = str(uuid.uuid5(uuid.NAMESPACE_URL, f'token-monitor-model-trends/claude/{age}'))
        codex = ('gpt-5.4', 'gpt-5.4-mini')[age % 2]
        claude = ('claude-sonnet-4-6', 'claude-opus-4-6')[(age // 2) % 2]
        codex_turns, claude_turns = 2 + (age * 3) % 9, 1 + (age * 5) % 13
        codex_path = (root / 'home/.codex/sessions' / stamp.strftime('%Y/%m/%d') /
                      f'rollout-{stamp:%Y-%m-%dT%H-%M-%S}-{codex_id}.jsonl')
        header = {'id': codex_id, 'timestamp': iso(stamp), 'cwd': workspace, 'originator': 'codex_cli_rs'}
        records = [
            {'timestamp': iso(stamp), 'type': 'session_meta', 'payload': header},
            {'timestamp': iso(stamp), 'type': 'turn_context', 'payload': {'model': codex, 'cwd': workspace}},
        ]
        records.extend(codex_turn(stamp, turn) for turn in range(1, codex_turns + 1))
        json_lines(codex_path, records)
        records = [claude_turn(stamp, claude_id, turn) for turn in range(1, claude_turns + 1)]
        for record in records:
            record['message']['model'] = claude
        json_lines(root / 'home/.claude/projects/model-trends' / f'{claude_id}.jsonl', records)
        models.update({codex: 140 * codex_turns, claude: 210 * claude_turns})
    return daily


def fixture_ranges(today, daily):
    firsts = {'last30': today - timedelta(days=29), 'last7': today - timedelta(days=6),
              'week': today - timedelta(days=(today.weekday() + 1) % 7)}
    return {key: {day: rows for day, rows in daily.items() if first.isoformat() <= day}
            for key, first in firsts.items()}


def rust_models(process, expected, today, count):
    events = RenderEvents(process)
    events.wait(0, render={'tokens': count})
    results = {}
    for period, daily in expected.items():
        started = time.perf_counter()
        send_command(process, f'models-{period}')
        deadline = started + 45
        last = None
        while time.perf_counter() < deadline:
            try:
                item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
            except Empty:
                break
            if isinstance(item, Exception):
                raise item
            stamp, event = item
            if stamp < started or event['event'] != 'modeltrends' or event['range'] != period:
                continue
            last = event['days']
            if last == daily:
                results[period] = last
                break
        if period not in results:
            raise ValueError(f'Rust {period} did not match the fixture for {today}. Last rows: {last}')
    send_command(process, 'quit')
    process.wait(timeout=10)
    return results


def javis_models(process, port, expected, today):
    url = f'http://127.0.0.1:{port}'

    def target():
        try:
            pages = read_json(f'{url}/json/list')
        except (OSError, ValueError):
            return None
        return next((p['webSocketDebuggerUrl'] for p in pages
                     if urlsplit(p['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)

    with closing(DevTools(repeat_until(target, 'Javis widget', process))) as widget:
        repeat_until(lambda: widget.evaluate('Boolean(window.tokenMonitor?.getDashboardHistory)') or None,
                     'history API', process)
        identity = widget.evaluate('window.tokenMonitor.getSettings().then(s => s.deviceId)')
        if identity != 'benchmark-windows':
            raise RuntimeError('Javis did not open the isolated benchmark profile')
        last = None
        query = '''(async () => {
            const history = await window.tokenMonitor.getDashboardHistory();
            if (!history?.daily?.length) return null;
            const range = (selection, todayKey) =>
                window.TokenMonitorFixedPeriodRanges.rangeForSelection(selection, {todayKey, locale: 'en'});
            const results = {};
            for (const period of ['last30', 'last7', 'week']) {
                const {start, end} = range(period, %s);
                const days = history.daily.filter(day => day.date >= start && day.date <= end);
                results[period] = Object.fromEntries(days.map(day => [day.date,
                    Object.fromEntries(Object.entries(day.perModel || {}).filter(([, row]) => row.tokens > 0)
                        .map(([model, row]) => [model, row.tokens]))
                ]));
            }
            const rollover = ['2023-12-30', '2023-12-31', '2024-01-01'].map(date => range('week', date));
            return {results, rollover};
        })()''' % json.dumps(today)

        def ready():
            nonlocal last
            last = widget.evaluate(query)
            if last:
                # Javis returns a sparse series. Expand empty dates so both
                # calendars compare against the same inclusive date range.
                for period, daily in expected.items():
                    for day in daily:
                        last['results'][period].setdefault(day, {})
            return last if last and last['results'] == expected else None

        try:
            result = repeat_until(ready, 'Javis per-model totals and fixed ranges', process, timeout=55)
        except TimeoutError as error:
            differences = {period: {day: (models, last['results'][period].get(day))
                                    for day, models in daily.items()
                                    if models != last['results'][period].get(day)}
                           for period, daily in expected.items()} if last else None
            raise TimeoutError(f'{error}. Different model rows: {differences}') from error

    if result['rollover'] != [
        {'start': '2023-12-24', 'end': '2023-12-30'},
        {'start': '2023-12-31', 'end': '2023-12-31'},
        {'start': '2023-12-31', 'end': '2024-01-01'},
    ]:
        raise ValueError(f"Javis week rollover differed: {result['rollover']}")
    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    process.wait(timeout=12)
    return result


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-model-trends-') as folder:
        root = Path(folder)
        now = datetime.now().astimezone()
        today = now.date().isoformat()
        daily = write_fixture(root, now)
        expected = fixture_ranges(now.date(), daily)
        profile, env = roots_and_settings(root)
        if rust:
            cmd = [str(exe), '--benchmark', '--scanner', str(scanner)]
            result = run_app(
                root, env, cmd, lambda process: rust_models(process, expected, today, sum(daily[today].values())), True,
            )
            result = {'results': result}
        else:
            path = profile / 'settings.json'
            settings = json.loads(path.read_text(encoding='utf-8'))
            settings['historyEnabled'] = True
            path.write_text(json.dumps(settings), encoding='utf-8')
            port = port_for_run()
            cmd = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
                   '--remote-debugging-address=127.0.0.1', '--no-first-run',
                   '--disable-backgrounding-occluded-windows']
            result = run_app(root, env, cmd, lambda process: javis_models(process, port, expected, today), False)
        if datetime.now().date() != now.date():
            raise RuntimeError('The local date changed during the replay')
    artifact = exe if rust else install / 'resources/app.asar'
    output = {'engine': args.engine, 'today': today, 'scannerSha256': scanner_sha,
              'appSha256': digest(artifact), **result}
    args.output.write_text(json.dumps(output, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({period: sum(sum(day.values()) for day in days.values())
                      for period, days in result['results'].items()}))


if __name__ == '__main__':
    main()
