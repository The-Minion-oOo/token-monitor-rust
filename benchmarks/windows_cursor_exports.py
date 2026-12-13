"""Check account-level Cursor exports using the pinned scanner and isolated Windows roots."""

import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import platform
import secrets
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, repeat_until, roots_and_settings, send_command
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256
from windows_model_pricing import fetch, periods


CLI = ('--offline', '--json', '--no-spinner', '--client', 'cursor', '--group-by', 'client,session,model')
CSV_HEADER = ('Date,Kind,Model,Max Mode,Input (w/ Cache Write),Input (w/o Cache Write),'
              'Cache Read,Output Tokens,Total Tokens,Cost\n')


def event(mark, request, conversation, model, counts, cents):
    input_tokens, output, cache_read, cache_write = counts
    return {'timestamp': str(int(mark.timestamp() * 1000)), 'usageEventId': request,
            'conversationId': conversation, 'model': model, 'chargedCents': 0,
            'tokenUsage': {'inputTokens': input_tokens, 'outputTokens': output, 'cacheReadTokens': cache_read,
                           'cacheWriteTokens': cache_write, 'totalCents': cents}}


def write_export(path, rows):
    path.parent.mkdir(parents=True, exist_ok=True)
    pending = path.with_suffix('.tmp')
    pending.write_text(json.dumps({'usageEventsDisplay': rows}), encoding='utf-8')
    pending.replace(path)


def write_csv(path, timestamp, count):
    stamp = timestamp.astimezone(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
    row = f'{stamp},Included,auto,No,0,{count},0,0,{count},$0.00\n'
    path.write_text(CSV_HEADER + row, encoding='utf-8')


def reference_usage(scanner, ref, source, env, date):
    reference_env = {**env, 'TOKSCALE_CONFIG_DIR': str(source.parent)}
    report = subprocess.check_output([str(scanner), *CLI, '--since', str(date), '--until', str(date)],
                                     env=reference_env, timeout=30)
    code = '''
const path = require('node:path');
const fs = require('node:fs');
const { sumTokens, sumOutputTokens, normalizeTokscaleModelNameForClient } = require(path.join(process.argv[1], 'src/shared/history.js'));
const {entries} = JSON.parse(fs.readFileSync(0));
const models = {};
for (const row of entries) {
  const label = normalizeTokscaleModelNameForClient(row.model, row.client);
  models[label] = (models[label] || 0) + sumTokens(row, row.client);
}
console.log(JSON.stringify({
  tokens: entries.reduce((sum, row) => sum + sumTokens(row, row.client), 0),
  output: entries.reduce((sum, row) => sum + sumOutputTokens(row, row.client), 0),
  cache_read: entries.reduce((sum, row) => sum + row.cacheRead, 0),
  cost: Number(entries.reduce((sum, row) => sum + row.cost, 0).toFixed(6)),
  models,
  sessions: entries.map(row => row.sessionId).sort()
}));
'''
    run = subprocess.run(['node', '-e', code, str(ref)], input=report, capture_output=True, check=True, timeout=20)
    return json.loads(run.stdout)


def ready(port, secret, expected, process):
    def usage():
        today = periods(port, secret).get('today', {})
        count = today.get('clients', {}).get('cursor')
        cost = today.get('clientCosts', {}).get('cursor')
        if count != expected['tokens'] or cost is None:
            return None
        assert abs(cost - expected['cost']) < 1e-6, (expected, today)
        result = {'tokens': count, 'cost': round(cost, 6), 'output': today['clientOutputs'].get('cursor', 0),
                  'cache_read': today['clientCacheReads'].get('cursor', 0), 'models': today['clientModels']['cursor']}
        assert all(result[key] == expected[key] for key in result), (expected, result)
        return result
    return repeat_until(usage, f'Cursor usage of {expected}', process, timeout=35)


def replay(root, exe, scanner, ref, *, override):
    _, env = roots_and_settings(root)
    private_config = Path(env['LOCALAPPDATA']) / 'TokenMonitorRust/tokscale'
    private_config.mkdir(parents=True)
    (private_config / 'settings.json').write_text(json.dumps({'colorPalette': 'blue'}), encoding='utf-8')
    source = ((root / 'Cursor exports, imported') if override else Path(env['HOME']) / '.config/tokscale') / 'cursor-cache'
    env['TOKSCALE_CONFIG_DIR'] = str(source.parent) if override else '  '
    today = datetime.now().astimezone().replace(minute=0, second=0, microsecond=0)
    previous = today - timedelta(days=1)
    partial = event(today, 'same-event', 'cursor-ide-fixture', 'default', (7, 1, 2, 1), 10)
    repeated = event(today, 'same-event', 'cursor-ide-fixture', 'default', (10, 2, 4, 1), 25)
    bot_id = event(today, 'bot-id', 'sand-subagent-fixture', 'default', (5, 2, 1, 0), 0)
    bot_model = event(today, 'bot-model', 'cursor-cli-fixture', 'grok-bot-fixture', (4, 1, 0, 0), 0)
    write_export(source / 'usage.json', [repeated, partial, repeated, bot_id, bot_model])
    write_csv(source / 'usage.csv', today, 1000)
    write_csv(source / 'usage.account-fixture.csv', today, 12)
    write_export(source / 'usage.side-account.json', [event(previous, 'prior-event', 'cursor-prior-fixture',
                                                           'auto', (6, 3, 2, 1), 20)])
    write_export(source / 'archive/usage.json', [event(today, 'ignored', 'ignored', 'auto', (600, 0, 0, 0), 0)])
    write_export(source / 'usage.backup-fixture.json', [event(today, 'backup', 'backup', 'auto', (500, 0, 0, 0), 0)])
    if override:
        write_export(Path(env['HOME']) / '.config/tokscale/cursor-cache/usage.json',
                     [event(today, 'other-source', 'other-source', 'auto', (1111, 0, 0, 0), 0)])
    else:
        env['USERPROFILE'] = str(root / 'windows profile')
        write_export(Path(env['USERPROFILE']) / '.config/tokscale/cursor-cache/usage.json',
                     [event(today, 'other-profile', 'other-profile', 'auto', (1234, 0, 0, 0), 0)])
    expected = reference_usage(scanner, ref, source, env, today.date())
    prior = reference_usage(scanner, ref, source, env, previous.date())
    assert expected['tokens'] == 42 and expected['cost'] == 0.25 and len(expected['sessions']) == 4, expected
    assert expected['models'] == {'cursor-auto': 37, 'grok-bot-fixture': 5}, expected
    assert prior['tokens'] == 12 and prior['cost'] == 0.20, prior
    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    cmd = [str(exe), '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']
    if not override:
        cmd.append('--benchmark')

    conflict = private_config / 'cursor-cache/usage.json'
    private_event = event(today, 'private-source', 'private-source', 'default', (2222, 0, 0, 0), 0)

    def verify_no_cursor(process):
        def non_cursor():
            today_usage = periods(port, secret).get('today', {})
            clients = today_usage.get('clients', {})
            assert clients.get('cursor', 0) in (0, expected['tokens']), today_usage
            if today_usage.get('totalTokens') == 0 and 'cursor' not in clients:
                return True
            return None

        return repeat_until(non_cursor, 'conflicting Cursor roots to stay out of usage', process, timeout=35)

    def collect(process):
        result = {'today': ready(port, secret, expected, process)}
        settings = json.loads((private_config / 'settings.json').read_text(encoding='utf-8'))
        assert settings['colorPalette'] == 'blue'
        assert [Path(path) for path in settings['scanner']['extraScanPaths']['cursor']] == [source]
        if override:
            write_export(conflict, [private_event])
            result['live_conflict_rejected'] = verify_no_cursor(process)
            conflict.unlink()
            result['after_conflict_removed'] = ready(port, secret, expected, process)
            return result
        events = RenderEvents(process)

        def check_prior():
            for row in fetch(port, secret, '/api/history').get('daily', []):
                if row['date'] == str(previous.date()) and row.get('perClient', {}).get('cursor', {}).get('tokens') == prior['tokens']:
                    return row['perClient']['cursor']['tokens']
            return None

        result['prior_day_tokens'] = repeat_until(check_prior, 'retained prior-day Cursor usage', process, timeout=35)
        send_command(process, 'search Grok Bot')
        events.wait(0, sessions={'matches': 2})
        result['grok_bot_sessions'] = 2

        revised = event(today, 'same-event', 'cursor-ide-fixture', 'default', (20, 5, 5, 2), 40)
        started = time.perf_counter()
        write_export(source / 'usage.json', [partial, revised, bot_id, partial, bot_model, revised])
        updated = {**expected, 'tokens': 57, 'cost': 0.40, 'output': 8, 'cache_read': 6,
                   'models': {**expected['models'], 'cursor-auto': 52}}
        result['after_update'] = ready(port, secret, updated, process)
        result['write_to_updated_hub_ms'] = round((time.perf_counter() - started) * 1000, 1)
        result['reference_after_update'] = reference_usage(scanner, ref, source, env, today.date())
        assert result['reference_after_update'] == updated
        return result

    result = run_app(root, env, cmd, collect, True)
    if override:
        write_export(conflict, [private_event])
        original = conflict.read_bytes()
        result['startup_conflict_rejected'] = run_app(root, env, cmd, verify_no_cursor, True)
        assert conflict.read_bytes() == original
    else:
        def collect_restart(process):
            return ready(port, secret, result['reference_after_update'], process)
        result['after_restart'] = run_app(root, env, cmd, collect_restart, True)
    return {'rust': result, 'reference_today': expected, 'reference_prior': prior}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True, help='archive from the pinned reference commit')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe, scanner, ref = (path.resolve(strict=True) for path in (args.exe, args.scanner, args.reference))
    scanner_hash = hashlib.sha256(scanner.read_bytes()).hexdigest()
    assert scanner_hash == SCANNER_SHA256
    history_file = 'src/shared/history.js'
    data = (ref / history_file).read_bytes()
    reference_blob = hashlib.sha1(f'blob {len(data)}\0'.encode('ascii') + data).hexdigest()
    assert reference_blob == REFERENCE_FILES[history_file]
    with tempfile.TemporaryDirectory(prefix='tm-cursor-exports-') as directory:
        root = Path(directory)
        result = {name: replay(root / name, exe, scanner, ref, override=override)
                  for name, override in (('default', False), ('external_config', True))}
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': scanner_hash, 'reference_commit': REFERENCE_HEAD,
                       'reference_history_blob': reference_blob, 'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
