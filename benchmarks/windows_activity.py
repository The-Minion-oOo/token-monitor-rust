"""Compare the Windows activity calendar and replay it with the source logs removed."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, time as clock_time, timedelta
import json
import os
from pathlib import Path
from queue import Empty
import subprocess
import tempfile
from urllib.parse import urlsplit
import uuid

import psutil
import websocket

from windows_baseline import (
    APP_PAGE, DevTools, RenderEvents, claude_turn, codex_turn, iso, json_lines, port_for_run,
    read_json, repeat_until, roots_and_settings, send_command,
)
from windows_session_search import SCANNER_SHA, digest


def write_activity_fixture(root, now):
    today = now.date()
    active = {}
    logs = []
    for age in range(371):
        if age in (3, 114, 123) or not (
            age < 3 or 115 <= age < 123 or age >= 369 or (age * 17 + age // 7) % 19 < 9
        ):
            continue
        day = today - timedelta(days=age)
        stamp = (datetime.combine(day, clock_time(12)).astimezone() if age else
                 max(datetime.combine(today, clock_time()).astimezone(), now - timedelta(minutes=2)))
        counts = (1 + (age * 3) % 11, 1 + (age * 7) % 17)
        if age == 0:
            counts = (9, 4)
        elif age % 5 == 2:
            counts = (counts[0], 0)
        elif age % 5 == 3:
            counts = (0, counts[1])
        for tool, turns in zip(('codex', 'claude'), counts):
            if turns == 0:
                continue
            session = str(uuid.uuid5(uuid.NAMESPACE_URL, f'token-monitor-activity/{tool}/{age}'))
            if tool == 'codex':
                path = (root / 'home/.codex/sessions' / stamp.strftime('%Y/%m/%d') /
                        f'rollout-{stamp:%Y-%m-%dT%H-%M-%S}-{session}.jsonl')
                workspace = str(root / 'fixture-project')
                records = [
                    {'timestamp': iso(stamp), 'type': 'session_meta',
                     'payload': {'id': session, 'timestamp': iso(stamp), 'cwd': workspace,
                                 'originator': 'codex_cli_rs'}},
                    {'timestamp': iso(stamp), 'type': 'turn_context',
                     'payload': {'model': 'gpt-5.4', 'cwd': workspace}},
                ]
                records.extend(codex_turn(stamp, turn) for turn in range(1, turns + 1))
            else:
                path = root / 'home/.claude/projects/fixture-project' / f'{session}.jsonl'
                records = [claude_turn(stamp, session, turn) for turn in range(1, turns + 1)]
            json_lines(path, records)
            logs.append(path)
        if age < 370:
            active[day.isoformat()] = [counts[0] * 140, counts[1] * 210]
    return dict(sorted(active.items())), logs


def rust_calendar(process, expected, live_today):
    events = RenderEvents(process)
    events.wait(0, render={'tokens': live_today})
    send_command(process, 'activity')
    while True:
        try:
            item = events.events.get(timeout=45)
        except Empty as error:
            raise TimeoutError('Rust did not render the activity calendar') from error
        if isinstance(item, Exception):
            raise item
        _, event = item
        if event['event'] == 'activity':
            break
    observed = dict(event.pop('active'))
    del event['event']
    if observed != expected:
        differences = {day: (expected.get(day), observed.get(day))
                       for day in expected.keys() | observed.keys()
                       if expected.get(day) != observed.get(day)}
        raise ValueError(f'Rust calendar differs from the fixture: {differences}')
    send_command(process, 'quit')
    process.wait(timeout=10)
    return {**event, 'active': observed}


def javis_calendar(process, port, today, expected):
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
        identity = widget.evaluate('window.tokenMonitor.getSettings().then(settings => settings.deviceId)')
        if identity != 'benchmark-windows':
            raise RuntimeError('Javis did not open the isolated benchmark profile')
        last = None

        def history_ready():
            nonlocal last
            last = widget.evaluate('''(async () => {
              const report = await window.tokenMonitor.getDashboardHistory();
              if (!report?.daily?.length) return null;
              return {
                first: report.daily[0].date, through: report.daily.at(-1).date,
                current: report.summary.currentStreak, longest: report.summary.longestStreak,
                active: Object.fromEntries(report.daily.filter(day => day.tokens > 0).map(day =>
                  [day.date, [day.perClient?.codex?.tokens || 0, day.perClient?.claude?.tokens || 0]]))
              };
            })()''')
            if last and last['active'].get(today) == expected[today]:
                return last
            return None

        try:
            result = repeat_until(history_ready, 'Javis activity calendar', process, timeout=50)
        except TimeoutError as error:
            raise TimeoutError(f'{error}. Last history: {str(last)[:500]}') from error
        if result['active'] != expected:
            differences = {day: (expected.get(day), result['active'].get(day))
                           for day in expected.keys() | result['active'].keys()
                           if expected.get(day) != result['active'].get(day)}
            raise ValueError(f'Javis calendar differs from the fixture: {differences}')
    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    process.wait(timeout=12)
    return result


def run_app(root, env, cmd, collect, rust):
    with (root / 'app.log').open('wb') as log:
        with subprocess.Popen(cmd, env=env, cwd=root, stderr=log,
                              stdin=subprocess.PIPE if rust else subprocess.DEVNULL,
                              stdout=subprocess.PIPE if rust else log) as process:
            try:
                return collect(process)
            finally:
                if process.poll() is None:
                    with suppress(psutil.NoSuchProcess):
                        for child in reversed(psutil.Process(process.pid).children(recursive=True)):
                            with suppress(psutil.NoSuchProcess):
                                child.terminate()
                    process.kill()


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-activity-') as folder:
        root = Path(folder)
        now = datetime.now().astimezone()
        today = now.date().isoformat()
        expected, logs = write_activity_fixture(root, now)
        profile, env = roots_and_settings(root)
        if rust:
            cmd = [str(exe), '--benchmark', '--scanner', str(scanner)]
            result = run_app(root, env, cmd, lambda process: rust_calendar(process, expected, sum(expected[today])), rust)
            for path in logs:
                path.unlink()
            retained = run_app(root, env, cmd, lambda process: rust_calendar(process, expected, 0), rust)
            if retained != result:
                raise ValueError('Retained calendar differs after source removal and restart')
            result['retention'] = {'removedLogs': len(logs), 'liveTodayAfterRestart': 0, 'matches': True}
        else:
            path = profile / 'settings.json'
            settings = json.loads(path.read_text(encoding='utf-8'))
            settings['historyEnabled'] = True
            path.write_text(json.dumps(settings), encoding='utf-8')
            port = port_for_run()
            cmd = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
                   '--remote-debugging-address=127.0.0.1', '--no-first-run',
                   '--disable-backgrounding-occluded-windows']
            result = run_app(root, env, cmd, lambda process: javis_calendar(process, port, today, expected), rust)
        if datetime.now().date() != now.date():
            raise RuntimeError('The local date changed during the replay')
    if (result['first'], result['through'], result['current'], result['longest']) != (
        (now.date() - timedelta(days=369)).isoformat(), today, 3, 8
    ):
        raise ValueError(f'Date bounds or streaks do not match the fixture: {result}')
    artifact = exe if rust else install / 'resources/app.asar'
    result = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact), **result}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f"{args.engine}: {len(result['active'])} active days, streaks {result['current']}/{result['longest']}")


if __name__ == '__main__':
    main()
