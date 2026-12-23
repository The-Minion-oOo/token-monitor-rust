"""Compare Windows dashboard and project data on the same large fixture."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, timedelta
from pathlib import Path
import json
import math
import os
import subprocess
import tempfile
import time
from urllib.parse import urlsplit

import psutil
import websocket

from windows_baseline import (APP_PAGE, DevTools, RenderEvents, fixture_timestamps, json_lines, port_for_run,
                              read_json, repeat_until, roots_and_settings, send_command,
                              write_fixture)
from windows_model_pricing import settings as set_custom_prices
from windows_saved_hubs import after_event, dashboard_trends
from windows_session_search import SCANNER_SHA, digest


def expected_ranges(now):
    dates = {'today': now.date(), 'last7': now.date() - timedelta(days=6),
             'month': now.date().replace(day=1), 'last30': now.date() - timedelta(days=29)}
    counts = {key: 0 for key in dates}
    for stamp in fixture_timestamps('large', now):
        for key, start in dates.items():
            counts[key] += start <= stamp.date() <= now.date()
    return counts, dates


def trend_days(now):
    ranges = {period: {(now.date() - timedelta(days=age)).isoformat(): {} for age in range(length)}
              for period, length in (('last30', 30), ('last7', 7))}
    for stamp in fixture_timestamps('large', now):
        for days in ranges.values():
            models = days.get(stamp.date().isoformat())
            if models is not None:
                for name, tokens in (('Codex', 140), ('Claude Code', 210)):
                    models[name] = models.get(name, 0) + tokens
    return ranges


def write_project_fixture(root):
    *_, today = write_fixture(root, 'large')
    (root / 'synthetic-project').mkdir()
    workspace = root / 'benchmark'
    workspace.mkdir()
    # Claude's real transcript messages carry the working directory.
    for path in (root / 'home/.claude/projects/benchmark').glob('*.jsonl'):
        records = [json.loads(line) for line in path.read_text(encoding='utf-8').splitlines()]
        for record in records:
            record['cwd'] = str(workspace)
        json_lines(path, records)
    return today


def verify_project_costs(rows, count):
    expected = [(210 * count, 0.00156 * count, 0), (140 * count, 0.00132 * count, 0)]
    if len(rows) != len(expected):
        raise ValueError(f'Expected two priced project rows: {rows}')
    for (tokens, cost, unpriced), (expected_tokens, expected_cost, expected_unpriced) in zip(
        sorted(rows), sorted(expected)
    ):
        if (tokens != expected_tokens or unpriced != expected_unpriced
                or not math.isclose(cost, expected_cost, rel_tol=0, abs_tol=1e-9)):
            raise ValueError(f'Project tokens, prices, or unpriced tokens differ: {rows}')


def verify_headline(headline, count):
    expected_tokens = 350 * count
    expected_cost = 0.00288 * count
    if (headline['tokens'] != expected_tokens or headline['unpricedTokens'] != 0
            or not math.isclose(headline['costUsd'], expected_cost, rel_tol=0, abs_tol=1e-9)):
        raise ValueError(f'Projects headline differs from priced fixture: {headline}')


def rust_dashboard(process, counts, now, check_costs=False, check_headline=False):
    events = RenderEvents(process)
    events.wait(0, render={'tokens': 350 * counts['today']})
    trends = {}
    send_command(process, 'dashboard-window')
    for period, daily in trend_days(now).items():
        dashboard_trends(process, events, period, 'tool', daily)
        trends[period] = {'days': len(daily), 'tokens': 350 * counts[period]}
    projects = {}
    for period in ('today', 'last7', 'month', 'last30'):
        count = counts[period]
        mark = time.perf_counter()
        send_command(process, f'projects-{period}')
        expected = {'groups': 2, 'codex': 140 * count, 'claude': 210 * count}
        ready, event = after_event(events, mark, 'projects', expected)
        projects[period] = {**expected, 'readyMs': round(1000 * (ready - mark))}
        if check_costs:
            verify_project_costs(event['estimates'], count)
            projects[period]['estimates'] = event['estimates']
        if check_headline:
            verify_headline(event['headline'], count)
            projects[period]['headline'] = event['headline']
    send_command(process, 'quit')
    process.wait(timeout=10)
    return {'trends': trends, 'projects': projects}


def javis_dashboard(process, port, counts, dates, check_costs=False, check_headline=False):
    url = f'http://127.0.0.1:{port}'

    def target():
        try:
            pages = read_json(f'{url}/json/list')
        except (OSError, ValueError):
            return None
        return next((page['webSocketDebuggerUrl'] for page in pages
                     if urlsplit(page['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)

    with closing(DevTools(repeat_until(target, 'Javis widget', process))) as widget:
        repeat_until(lambda: widget.evaluate('Boolean(window.tokenMonitor?.getSettings)') or None,
                     'renderer preload', process)
        identity = widget.evaluate('window.tokenMonitor.getSettings().then(settings => settings.deviceId)')
        if identity != 'benchmark-windows':
            raise RuntimeError('Javis did not open the isolated benchmark profile')
        today = 350 * counts['today']

        def today_ready():
            tokens = widget.evaluate('''(async () => {
                const result = await window.tokenMonitor.getStats();
                return (result?.stats ?? result)?.periods?.today?.totalTokens;
            })()''')
            return tokens if tokens == today else None

        repeat_until(today_ready, 'Javis Today total', process)

        last_projects = None

        def projects_ready():
            nonlocal last_projects
            last_projects = widget.evaluate('''(async () => {
                const result = await window.tokenMonitor.getStats();
                const stats = result?.stats ?? result;
                const rows = window.TokenMonitorProjectRows.projectRowsForPeriod(stats?.periods?.today, {
                    nativeProjects: stats?.nativeProjects?.today || {}
                });
                return rows.map(row => ({
                    label: row.name, tokens: row.value, clients: row.clientTokens, cost: row.cost,
                    unpriced: row.unpricedTokens ?? 0
                }));
            })()''')
            return last_projects if len(last_projects) == 2 else None

        try:
            projects = repeat_until(projects_ready, 'two Javis project rows', process, timeout=35)
        except TimeoutError as error:
            raise TimeoutError(f'{error}, last renderer project rows: {last_projects}') from error
        projects.sort(key=lambda row: row['label'])
        labels = {row['label']: row['tokens'] for row in projects}
        expected = {'benchmark': 210 * counts['today'], 'synthetic-project': 140 * counts['today']}
        if labels != expected:
            raise ValueError(f'Javis project labels or totals differ from the fixture: {labels}')
        if check_costs:
            verify_project_costs(
                [(row['tokens'], row['cost'], row['unpriced']) for row in projects],
                counts['today'],
            )
        else:
            for row in projects:
                row.pop('cost', None)
                row.pop('unpriced', None)

        headline = None
        if check_headline:
            headline = widget.evaluate("""(async () => {
                const result = await window.tokenMonitor.getStats();
                const today = (result?.stats ?? result).periods.today;
                return {
                    tokens: today.totalTokens,
                    costUsd: today.costUsd,
                    unpricedTokens: today.unpricedTokens ?? 0,
                };
            })()""")
            verify_headline(headline, counts['today'])

        def history_ready():
            daily = widget.evaluate('''(async () => {
                const result = await window.tokenMonitor.getDashboardHistory();
                return (result?.daily || []).map(p => [p.date, Number(p.tokens ?? p.totalTokens ?? 0)]);
            })()''')
            trend = {key: value for key, value in daily}
            trend[dates['today'].isoformat()] = today
            first = dates['last30']
            if all((first + timedelta(days=i)).isoformat() in trend for i in range(30)):
                return trend
            return None

        daily = repeat_until(history_ready, '30 days of Javis dashboard data', process, timeout=60)
        trends = {}
        for period, days in (('last7', 7), ('last30', 30)):
            total = sum(daily[(dates[period] + timedelta(days=i)).isoformat()] for i in range(days))
            if total != 350 * counts[period]:
                raise ValueError(f'{period} Javis dashboard total differs from fixture: {total}')
            trends[period] = {'days': days, 'tokens': total}

    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    process.wait(timeout=12)
    result = {'trends': trends, 'todayProjects': projects}
    if check_headline:
        result['todayHeadline'] = headline
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--reference-install', type=Path)
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--check-costs', action='store_true')
    parser.add_argument('--check-headline', action='store_true',
                        help='Compare the Projects headline with the generated custom prices')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.check_headline and not args.check_costs:
        parser.error('--check-headline requires --check-costs')

    install = args.reference_install or Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != args.scanner_sha256:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    exe = install / 'Token Monitor.exe' if args.engine == 'electron' else args.rust_exe.resolve(strict=True)

    with tempfile.TemporaryDirectory(prefix='token-monitor-dashboard-') as folder:
        root = Path(folder)
        now = datetime.now().astimezone()
        counts, dates = expected_ranges(now)
        today = write_project_fixture(root)
        if today != counts['today'] * 350:
            raise RuntimeError('The generated fixture differs from the replay counts')
        profile, env = roots_and_settings(root)
        if args.check_costs:
            set_custom_prices(root, profile, args.engine == 'rust')
        if args.engine == 'electron':
            settings_file = profile / 'settings.json'
            settings = json.loads(settings_file.read_text(encoding='utf-8'))
            settings.update(projectsEnabled=True, historyEnabled=True)
            settings['lastViewState']['breakdown'] = 'project'
            settings_file.write_text(json.dumps(settings), encoding='utf-8')
            port = port_for_run()
            cmd = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
                   '--remote-debugging-address=127.0.0.1', '--no-first-run',
                   '--disable-backgrounding-occluded-windows']
        else:
            cmd = [str(exe), '--benchmark', '--scanner', str(scanner)]
        with (root / 'app.log').open('wb') as log:
            rust = args.engine == 'rust'
            process = subprocess.Popen(cmd, env=env, cwd=root, stderr=log,
                                       stdin=subprocess.PIPE if rust else subprocess.DEVNULL,
                                       stdout=subprocess.PIPE if rust else log)
            try:
                if rust:
                    result = rust_dashboard(process, counts, now, args.check_costs, args.check_headline)
                else:
                    result = javis_dashboard(process, port, counts, dates, args.check_costs, args.check_headline)
            finally:
                if process.poll() is None:
                    with suppress(psutil.NoSuchProcess):
                        for child in reversed(psutil.Process(process.pid).children(recursive=True)):
                            with suppress(psutil.NoSuchProcess):
                                child.terminate()
                    process.kill()
                    process.wait(timeout=10)
                for handle in (process.stdin, process.stdout):
                    if handle:
                        handle.close()
        if datetime.now().date() != now.date():
            raise RuntimeError('The local date changed during the replay')
    result = {'engine': args.engine, 'date': dates['today'].isoformat(),
              'scannerSha256': scanner_sha, 'exeSha256': digest(exe), **result}
    if args.engine == 'electron' and args.check_costs:
        result['appAsarSha256'] = digest(install / 'resources/app.asar')
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result))


if __name__ == '__main__':
    main()
