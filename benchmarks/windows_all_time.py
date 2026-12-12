"""Compare authenticated Windows Hub totals using only generated usage and offline prices."""

import argparse
from contextlib import suppress
from datetime import datetime, timedelta
import hashlib
import json
import math
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time
from urllib.error import URLError
from urllib.request import Request
import uuid

import psutil

from windows_baseline import HTTP, claude_turn, codex_turn, iso, json_lines, port_for_run, roots_and_settings


SCANNER_SHA = '050ef2bd36af86adc7c135c909bbde3b3a0a1026a43ed3c0acabaf23b2c78b37'
PRICES = {
    'gpt-5.4': {'input_cost_per_token': 2.5e-6, 'output_cost_per_token': 15e-6},
    'claude-sonnet-4-6': {'input_cost_per_token': 3e-6, 'output_cost_per_token': 15e-6},
}


def write_mixed_fixture(root):
    stamp = datetime.now().replace(hour=0, minute=0, second=0, microsecond=0).astimezone()
    home = root / 'home'
    project = r'C:\synthetic-project'
    codex = str(uuid.uuid5(uuid.NAMESPACE_URL, 'token-monitor-all-time/codex'))
    session = str(uuid.uuid5(uuid.NAMESPACE_URL, 'token-monitor-all-time/claude'))
    path = home / '.codex' / 'sessions' / stamp.strftime('%Y/%m/%d') / f'rollout-{stamp:%Y-%m-%dT%H-%M-%S}-{codex}.jsonl'
    json_lines(path, [
        {'timestamp': iso(stamp), 'type': 'session_meta', 'payload': {
            'id': codex, 'timestamp': iso(stamp), 'cwd': project, 'originator': 'codex_cli_rs'}},
        {'timestamp': iso(stamp), 'type': 'turn_context', 'payload': {'model': 'gpt-5.4', 'cwd': project}},
        codex_turn(stamp, 1),
    ])
    claude = home / '.claude' / 'projects' / 'benchmark'
    json_lines(claude / f'{session}.jsonl', [claude_turn(stamp, session, 1)])
    stamp -= timedelta(days=401)
    session = str(uuid.uuid5(uuid.NAMESPACE_URL, 'token-monitor-all-time/old'))
    record = claude_turn(stamp, session, 1)
    record['message']['model'] = 'fixture-unknown-6172'
    json_lines(claude / f'{session}.jsonl', [record])


def run(engine, exe, scanner, root, scenario, models=False):
    profile, env = roots_and_settings(root)
    calendar = scenario == 'calendar'
    prices_by_model = PRICES
    expected = 560 if scenario == 'mixed' else 0
    if calendar:
        from windows_period_models import add_calendar_turns, CALENDAR_PRICES
        write_mixed_fixture(root)
        expected = 560 + add_calendar_turns(root)
        prices_by_model = {**PRICES, **CALENDAR_PRICES}
    elif scenario == 'mixed':
        write_mixed_fixture(root)
    fixture_digest = hashlib.sha256()
    home = root / 'home'
    for path in sorted(home.rglob('*.jsonl')):
        fixture_digest.update(path.relative_to(home).as_posix().encode('utf-8') + b'\0')
        fixture_digest.update(path.read_bytes() + b'\0')
    for base in [root / 'tokscale', root / 'home' / '.config' / 'tokscale']:
        cache = base / 'cache'
        cache.mkdir(parents=True, exist_ok=True)
        for key in ('litellm', 'openrouter', 'models-dev'):
            prices = prices_by_model if key == 'litellm' else {}
            (cache / f'pricing-{key}.json').write_text(
                json.dumps({'timestamp': int(time.time()), 'data': prices}), encoding='utf-8')
    port = port_for_run()
    secret = secrets.token_urlsafe(32)
    if engine == 'electron':
        settings_file = profile / 'settings.json'
        settings = json.loads(settings_file.read_text())
        settings.update(hubMode='host', hubHostPort=port, hubHostSecret=secret)
        settings_file.write_text(json.dumps(settings), encoding='utf-8')
        command = [exe, f'--user-data-dir={profile}', '--no-first-run']
    else:
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        command = [exe, '--benchmark', '--scanner', scanner, '--hub', '--hub-bind', f'127.0.0.1:{port}']
    request = Request(f'http://127.0.0.1:{port}/api/stats', headers={'Authorization': f'Bearer {secret}'})
    with (root / 'app.log').open('wb') as log:
        process = subprocess.Popen(command, cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    try:
        deadline = time.monotonic() + 90
        periods = {}
        while process.poll() is None and time.monotonic() < deadline:
            try:
                with HTTP.open(request, timeout=3) as response:
                    payload = json.load(response)
                periods = payload.get('stats', payload).get('periods', {})
                if periods.get('allTime', {}).get('totalTokens') == expected and (
                        not calendar or all('models' in periods.get(key, {}) for key in ('today', 'month'))):
                    break
            except (URLError, TimeoutError):
                pass
            time.sleep(0.5)
        if periods.get('allTime', {}).get('totalTokens') != expected:
            observed = {k: v.get('totalTokens') for k, v in periods.items()}
            raise RuntimeError(f'{engine} did not publish the {expected}-token fixture: {observed}')
        fields = ('totalTokens', 'clients', 'costUsd', 'clientCosts', 'unpricedTokens', 'clientUnpricedTokens')
        observed = {key: {f: periods[key][f] for f in fields if f in periods[key]}
                    for key in ('today', 'month', 'allTime') if key in periods}
        if models or calendar:
            model_fields = ('models', 'modelCosts', 'modelUnpricedTokens', 'clientModels',
                            'clientModelCosts', 'clientModelUnpricedTokens')
            for period_name in observed if calendar else ('allTime',):
                observed[period_name].update({key: periods[period_name][key] for key in model_fields
                                             if key in periods[period_name]})
        return observed, fixture_digest.hexdigest()
    finally:
        if process.poll() is None:
            children = psutil.Process(process.pid).children(recursive=True)
            for child in reversed(children):
                with suppress(psutil.NoSuchProcess):
                    child.terminate()
            process.kill()
            process.wait(10)
            psutil.wait_procs(children, timeout=3)


def verify(periods, engine, scenario):
    for name in ('today', 'allTime'):
        period = periods[name]
        mixed = scenario == 'mixed'
        historical = mixed and name == 'allTime'
        codex, claude = (140, 210) if mixed else (0, 0)
        if historical:
            claude += 210
        expected_cost = 0.0022 if mixed else 0
        if period['totalTokens'] != codex + claude:
            raise ValueError(f'{engine} {name} differs from fixture totals: {period}')
        verify_cost = name == 'allTime' or engine == 'electron'
        if verify_cost and not math.isclose(period['costUsd'], expected_cost, abs_tol=1e-12):
            raise ValueError(f'{engine} {name} differs from fixture cost: {period}')
        for client, count, cost in [('codex', codex, 0.00085), ('claude', claude, 0.00135)]:
            if period['clients'].get(client, 0) != count:
                raise ValueError(f'{engine} {name} token count differs for {client}: {period}')
            if verify_cost:
                actual_cost = period['clientCosts'].get(client, 0)
                if not math.isclose(actual_cost, cost if mixed else 0, abs_tol=1e-12):
                    raise ValueError(f'{engine} {name} cost differs for {client}: {period}')
    if engine == 'rust':
        lifetime = periods['allTime']
        missing = 210 if scenario == 'mixed' else 0
        if (lifetime['unpricedTokens'] != missing
                or lifetime['clientUnpricedTokens'] != {'codex': 0, 'claude': missing}):
            raise ValueError(f'Rust All Time unpriced counts differ from fixture: {lifetime}')


def verify_models(period, engine, scenario):
    codex, claude, unknown = 'gpt-5.4', 'claude-sonnet-4-6', 'fixture-unknown-6172'
    expected = {codex: 140, claude: 210, unknown: 210} if scenario == 'mixed' else {}
    if period['models'] != expected:
        raise ValueError(f'{engine} model token counts differ: {period["models"]}')
    clients = {'codex': {codex: 140}, 'claude': {claude: 210, unknown: 210}} if expected else {}
    actual_clients = {key: rows for key, rows in period['clientModels'].items() if rows}
    if actual_clients != clients:
        raise ValueError(f'{engine} per-client model counts differ: {actual_clients}')
    costs = {codex: 0.00085, claude: 0.00135} if expected else {}
    scopes = [(period['modelCosts'], costs)]
    for client in clients.keys() | period['clientModelCosts'].keys():
        scopes.append((period['clientModelCosts'].get(client, {}),
                       {model: costs[model] for model in clients.get(client, {}) if model in costs}))
    for actual, expected_costs in scopes:
        if actual.keys() != expected_costs.keys() or any(
                not math.isclose(actual[key], value, abs_tol=1e-12) for key, value in expected_costs.items()):
            raise ValueError(f'{engine} model costs differ: {actual} vs {expected_costs}')
    if engine == 'rust':
        missing = {unknown: 210} if expected else {}
        if period['modelUnpricedTokens'] != missing:
            raise ValueError(f'Rust unpriced model count differs: {period["modelUnpricedTokens"]}')
        by_client = {key: rows for key, rows in period['clientModelUnpricedTokens'].items() if rows}
        if by_client != ({'claude': missing} if expected else {}):
            raise ValueError(f'Rust per-client unpriced model counts differ: {by_client}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('rust', 'electron'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--scenario', choices=('mixed', 'empty', 'calendar'), default='mixed')
    parser.add_argument('--models', action='store_true', help='Check All Time model and client/model rows')
    args = parser.parse_args()
    install = Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner = install / 'resources/app.asar.unpacked/node_modules/@tokscale/cli-win32-x64-msvc/bin/tokscale.exe'
    if hashlib.sha256(scanner.read_bytes()).hexdigest() != SCANNER_SHA:
        raise RuntimeError('Installed scanner differs from the pinned Windows baseline')
    exe = install / 'Token Monitor.exe' if args.engine == 'electron' else args.rust_exe.resolve()
    with tempfile.TemporaryDirectory(prefix='token-monitor-all-time-') as directory:
        periods, fixture_sha = run(args.engine, exe, scanner, Path(directory), args.scenario, args.models)
    if args.scenario == 'calendar':
        from windows_period_models import verify_calendar
        verify_calendar(periods, args.engine)
    else:
        verify(periods, args.engine, args.scenario)
        if args.models:
            verify_models(periods['allTime'], args.engine, args.scenario)
    result = {'engine': args.engine, 'scenario': args.scenario, 'date': datetime.now().date().isoformat(),
              'exeSha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
              'scannerSha256': SCANNER_SHA, 'fixtureSha256': fixture_sha, 'periods': periods}
    if args.engine == 'electron':
        result['appAsarSha256'] = hashlib.sha256((install / 'resources/app.asar').read_bytes()).hexdigest()
    json.dump(result, sys.stdout, indent=2)
    print()


if __name__ == '__main__':
    main()
