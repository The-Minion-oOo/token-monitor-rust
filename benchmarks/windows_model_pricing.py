"""Replay custom Codex and Claude prices through the Windows Android Hub."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, timedelta
import json
import math
import os
from pathlib import Path
import secrets
import tempfile
from urllib.error import URLError
from urllib.request import Request

import websocket

from windows_activity import run_app
from windows_baseline import (
    DevTools, HTTP, claude_turn, json_lines, port_for_run, read_json, repeat_until,
    roots_and_settings, send_command, write_fixture,
)
from windows_session_search import SCANNER_SHA, digest

CODEX = 'gpt-5.4'
CLAUDE = 'claude-sonnet-4-6'
PERIODS = ('today', 'month', 'allTime')
NAMES = {CODEX: 'Daily Codex', CLAUDE: 'Daily Claude'}
RATES = [
    {'modelId': CODEX, 'inputPerM': 6, 'outputPerM': 18, 'cacheReadPerM': 2},
    {'modelId': CLAUDE, 'inputPerM': 4, 'outputPerM': 16, 'cacheReadPerM': 1,
     'cacheWritePerM': 5, 'cacheWrite1hPerM': 8},
]
RATE_KEYS = {
    'inputPerM': 'input_cost_per_million_tokens',
    'outputPerM': 'output_cost_per_million_tokens',
    'cacheReadPerM': 'cache_read_input_token_cost_per_million_tokens',
    'cacheWritePerM': 'cache_creation_input_token_cost_per_million_tokens',
    'cacheWrite1hPerM': 'cache_creation_input_token_cost_per_million_tokens_above_1hr',
}


def fixture(root):
    codex, claude, claude_id, _ = write_fixture(root, 'small')
    rows = [json.loads(row) for row in codex.read_text(encoding='utf-8').splitlines()]
    for value in rows[-1]['payload']['info'].values():
        value['cached_input_tokens'] = 20
        value['reasoning_output_tokens'] = 10
    json_lines(codex, rows)
    today = datetime.now().astimezone()
    yesterday = (today - timedelta(days=1)).replace(hour=12, minute=0)
    prior_id = '145fe800-1162-4431-996b-4efd9de6fd43'
    prior = claude.with_name(f'{prior_id}.jsonl')
    for path, session, stamp in [(claude, claude_id, today), (prior, prior_id, yesterday)]:
        row = claude_turn(stamp, session, 1)
        row['message']['usage'].update(
            cache_read_input_tokens=20, cache_creation_input_tokens=30,
            cache_creation={'ephemeral_5m_input_tokens': 20, 'ephemeral_1h_input_tokens': 10},
        )
        json_lines(path, [row])
    return prior, yesterday.date()


def settings(root, profile, rust):
    if rust:
        models = {
            row['modelId']: {key: row[field] for field, key in RATE_KEYS.items() if field in row}
            for row in RATES
        }
        (root / 'tokscale/custom-pricing.json').write_text(json.dumps({'models': models}), encoding='utf-8')
        state = root / 'usage'
        state.mkdir(exist_ok=True)
        (state / 'model-aliases.json').write_text(json.dumps(NAMES), encoding='utf-8')
    else:
        path = profile / 'settings.json'
        saved = json.loads(path.read_text(encoding='utf-8'))
        saved.update(customModelPricing=RATES, modelAliases=NAMES, modelAliasGrouping='off')
        path.write_text(json.dumps(saved), encoding='utf-8')


def fetch(port, secret, route):
    request = Request(f'http://127.0.0.1:{port}{route}', headers={'Authorization': f'Bearer {secret}'})
    try:
        with HTTP.open(request, timeout=3) as response:
            return json.load(response)
    except (URLError, TimeoutError):
        return {}


def periods(port, secret):
    stats = fetch(port, secret, '/api/stats')
    return stats.get('stats', stats).get('periods', {})


def brief(period):
    return {field: period[field] for field in ('totalTokens', 'costUsd', 'models', 'modelCosts',
                                               'unpricedTokens') if field in period}


def stream_costs(port, secret):
    request = Request(f'http://127.0.0.1:{port}/api/stats/stream', headers={
        'Authorization': f'Bearer {secret}', 'Accept': 'text/event-stream', 'x-token-monitor-stream': '4',
    })
    with HTTP.open(request, timeout=5) as response:
        data = []
        for line in response:
            if line.startswith(b'data:'):
                data.append(line[5:].strip())
            elif not line.strip() and data:
                message = json.loads(b'\n'.join(data))
                if message['type'] != 'stats':
                    raise ValueError('The Android stream did not start with a full snapshot')
                return {name: brief(message['stats']['periods'][name]) for name in PERIODS}
    raise EOFError('The Android stream closed before publishing its snapshot')


def wait_costs(process, port, secret, previous_in_month):
    expected = {'today': 1, 'month': 1 + previous_in_month, 'allTime': 2}

    def check():
        stats = periods(port, secret)
        for name, claude_sessions in expected.items():
            period = stats.get(name, {})
            costs = period.get('modelCosts', {})
            if (period.get('totalTokens') != 140 + claude_sessions * 260
                    or period.get('models') != {CODEX: 140, CLAUDE: claude_sessions * 260}
                    or not math.isclose(costs.get(CODEX, -1), 0.00124, abs_tol=1e-12)
                    or not math.isclose(costs.get(CLAUDE, -1), claude_sessions * 0.00176, abs_tol=1e-12)
                    or not math.isclose(period.get('costUsd', -1), 0.00124 + claude_sessions * 0.00176,
                                        abs_tol=1e-12)):
                return None
        return {name: brief(stats[name]) for name in PERIODS}

    try:
        return repeat_until(check, 'custom rates, model IDs, and token totals', process, timeout=60)
    except TimeoutError as error:
        actual = {name: brief(period) for name, period in periods(port, secret).items()}
        raise ValueError(f'Unexpected model costs: {actual}') from error


def check_retention(process, port, secret, prior, date):
    def yesterday():
        return next((day for day in fetch(port, secret, '/api/history').get('daily', [])
                     if day['date'] == date.isoformat() and day['tokens'] == 260), None)

    repeat_until(yesterday, 'retained usage before source removal', process, timeout=30)
    prior.unlink()
    send_command(process, 'refresh')

    def after_removal():
        stats = periods(port, secret)
        lifetime = stats.get('allTime', {})
        month = stats.get('month', {})
        retained = yesterday()
        if lifetime.get('totalTokens') != 400 or not retained:
            return None
        if date.month == datetime.now().month and (
                month.get('totalTokens') != 660 or 'costUsd' in month):
            return None
        if stats['today']['totalTokens'] != 400 or not math.isclose(lifetime['costUsd'], 0.003, abs_tol=1e-12):
            raise ValueError('The remaining session costs changed after deleting yesterday’s log')
        return {'retainedTokens': retained['tokens'], 'retainedCostUsd': retained.get('costUsd'),
                'allTime': brief(lifetime), 'month': brief(month)}

    return repeat_until(after_removal, 'retained history and current log costs', process, timeout=45)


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-model-pricing-') as folder:
        root = Path(folder)
        prior, date = fixture(root)
        profile, env = roots_and_settings(root)
        settings(root, profile, rust)
        port = port_for_run()
        secret = secrets.token_urlsafe(32)
        if rust:
            env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
            command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
                       '--hub-bind', f'127.0.0.1:{port}']
        else:
            path = profile / 'settings.json'
            saved = json.loads(path.read_text(encoding='utf-8'))
            saved.update(hubMode='host', hubHostPort=port, hubHostSecret=secret)
            path.write_text(json.dumps(saved), encoding='utf-8')
            debug = port_for_run()
            command = [str(exe), f'--user-data-dir={profile}', '--no-first-run',
                       f'--remote-debugging-port={debug}', '--remote-debugging-address=127.0.0.1']

        def collect(process, remove):
            result = {'periods': wait_costs(process, port, secret, date.month == datetime.now().month)}
            if rust:
                if stream_costs(port, secret) != result['periods']:
                    raise ValueError('Android stream costs differ from the authenticated snapshot')
                result['androidStreamMatched'] = True
            if remove:
                result['afterRemovingYesterday'] = check_retention(process, port, secret, prior, date)
            if rust:
                send_command(process, 'quit')
            else:
                target = read_json(f'http://127.0.0.1:{debug}/json/version')['webSocketDebuggerUrl']
                with closing(DevTools(target)) as browser, suppress(OSError, websocket.WebSocketException):
                    browser.call('Browser.close')
            process.wait(timeout=12)
            return result

        first = run_app(root, env, command, lambda process: collect(process, False), rust)
        again = run_app(root, env, command, lambda process: collect(process, rust), rust)
        if first['periods'] != again['periods']:
            raise ValueError('Costs changed after a restart')
    artifact = exe if rust else install / 'resources/app.asar'
    output = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact),
              **again, 'sameAfterRestart': True}
    args.output.write_text(json.dumps(output, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(output), flush=True)


if __name__ == '__main__':
    main()
