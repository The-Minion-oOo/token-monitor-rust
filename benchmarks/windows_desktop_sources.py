"""Replay desktop usage sources against the pinned Windows scanner and Javis normalizer."""

import argparse
from contextlib import closing
from copy import deepcopy
from datetime import datetime
import hashlib
import json
from pathlib import Path
import platform
import secrets
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import port_for_run, repeat_until, roots_and_settings, send_command
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256, open_db, ticks
from windows_ide_sources import REFERENCE, compare_hub, instant, write
from windows_model_pricing import periods

CLIENTS = 'cherrystudio,lmstudio,micode,micode-desktop,muse,unsloth'
TOKEN_FIELDS = ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')


def cherry_studio(root, mark):
    def response(key, prompt, output, read, cache_write):
        return {'type': 'assistant', 'sessionId': key, 'requestId': key + '-request',
                'timestamp': instant(mark), 'message': {'id': key + '-response', 'model': 'deepseek-v4-pro',
                    'usage': {'input_tokens': prompt, 'output_tokens': output,
                              'cache_read_input_tokens': read, 'cache_creation_input_tokens': cache_write}}}

    previous, current = (root / part for part in ('.claude/projects', 'Data/Agents/.claude/projects'))
    relative = 'fixture-project/shared.jsonl'
    active = response('shared', 20, 6, 4, 2)
    write(previous / relative, [response('shared', 300, 60, 0, 0)], lines=True)
    write(current / relative, [active, active], lines=True)
    write(previous / 'fixture-project/legacy.jsonl', [response('legacy', 10, 2, 0, 0)], lines=True)
    with closing(open_db(root / 'Data/cherrystudio.sqlite')) as db, db:
        db.execute('''CREATE TABLE ai_usage_record (
            id TEXT PRIMARY KEY, record_kind TEXT, message_kind TEXT, message_id TEXT,
            provider_id TEXT, model_id TEXT, input_tokens INTEGER, output_tokens INTEGER,
            cache_read_tokens INTEGER, cache_write_tokens INTEGER, reasoning_tokens INTEGER,
            cost REAL, cost_currency TEXT, created_at INTEGER)''')
        db.execute('INSERT INTO ai_usage_record VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
                   ('chat-ledger', 'invocation', 'chat', None, 'deepseek', 'deepseek-flash',
                    1000, 200, 800, 50, 25, 0.01, 'USD', ticks(mark)))


def lm_response(mark, key, prompt, output, cached, reasoning):
    message = {'id': key, 'model': 'local-fixture-model',
               'output': [{'type': 'reasoning'}, {'type': 'message'}],
               'usage': {'input_tokens': prompt, 'output_tokens': output, 'total_tokens': prompt + output,
                         'input_tokens_details': {'cached_tokens': cached},
                         'output_tokens_details': {'reasoning_tokens': reasoning}}}
    return f'[{mark:%Y-%m-%d %H:%M:%S}][INFO][local-fixture-model]\n' + json.dumps(message) + '\n'


def mimo(path, mark):
    with closing(open_db(path)) as db, db:
        db.execute('CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, version TEXT)')
        db.execute('CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT)')
        cases = [('cli-fixture', '1.2.3', 50, 20, 10, 3, 4, 0.03),
                 ('desktop-fixture', 'desktop-ae1926', 15, 9, 4, 0, 2, 0.05)]
        for key, version, prompt, output, read, written, reasoning, amount in cases:
            db.execute('INSERT INTO session VALUES (?, ?, ?)', (key, 'C:/fixture/project', version))
            message = {'id': key + '-reply', 'role': 'assistant', 'modelID': 'mimo-v2.5-pro',
                       'providerID': 'xiaomi', 'cost': amount, 'time': {'created': ticks(mark)},
                       'tokens': {'input': prompt, 'output': output, 'reasoning': reasoning,
                                  'cache': {'read': read, 'write': written}}}
            db.execute('INSERT INTO message VALUES (?, ?, ?)', (message['id'], key, json.dumps(message)))


def muse(path, mark):
    event = {'kind': 'model_completed', 'model': 'muse-spark-1.3', 'duration_ms': 100,
             'usage': {'input_tokens': 100, 'output_tokens': 20, 'cached_tokens': 22,
                       'cache_write_tokens': 3, 'reasoning_tokens': 7}}
    write(path, [{'schema_version': 1, 'stream': {'kind': 'session', 'id': 'muse-fixture'},
                  'sequence': 1, 'recorded_at': ticks(mark) * 1000, 'record_type': 'event',
                  'payload_type': 'runtime.session', 'payload_schema_version': 1,
                  'payload': {'kind': 'run', 'run_id': 'fixture-run', 'event': event}}], lines=True)


def unsloth(path, mark):
    with closing(open_db(path)) as db, db:
        db.executescript('''
            CREATE TABLE chat_threads (id TEXT PRIMARY KEY, model_id TEXT);
            CREATE TABLE chat_messages (id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, metadata_json TEXT, created_at INTEGER);
            CREATE TABLE api_usage_events (id TEXT PRIMARY KEY, endpoint TEXT, model TEXT, status TEXT,
                                           prompt_tokens INTEGER, completion_tokens INTEGER, total_tokens INTEGER,
                                           created_at INTEGER);
        ''')
        cases = [('local-chat', 'local-fixture-model', 'local', 100, 40, 30, 10, 5),
                 ('remote-chat', 'cloud-fixture-model', 'openrouter', 10, 5, 0, 0, 0)]
        for key, model, provider, prompt, output, read, written, reasoning in cases:
            db.execute('INSERT INTO chat_threads VALUES (?, ?)', (key, model))
            metadata = {'contextUsage': {'promptTokens': prompt, 'completionTokens': output,
                                         'totalTokens': prompt + output, 'cachedTokens': read,
                                         'cacheWriteTokens': written, 'reasoningTokens': reasoning},
                        'responseDetails': {'responseModelId': model, 'providerType': provider}}
            db.execute('INSERT INTO chat_messages VALUES (?, ?, ?, ?, ?)',
                       (key + '-reply', key, 'assistant', json.dumps(metadata), ticks(mark)))
        db.execute('INSERT INTO api_usage_events VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
                   ('local-api', '/v1/chat/completions', 'local-api-model', 'completed', 20, 7, 27, ticks(mark)))


def reference(scanner, ref, env, mark):
    day = str(mark.date())
    scan = subprocess.run([str(scanner), '--offline', '--json', '--no-spinner', '--client', CLIENTS,
                           '--group-by', 'client,model', '--since', day, '--until', day],
                          env=env, capture_output=True, check=True, timeout=35)
    normalized = subprocess.run(['node', '-e', REFERENCE, str(ref)], input=scan.stdout,
                                capture_output=True, check=True, timeout=25)
    javis = json.loads(normalized.stdout)
    javis.pop('kilo_cost')
    rows = json.loads(scan.stdout)['entries']
    expected = deepcopy(javis['tools'])
    raw = []
    for row in rows:
        client, model = row['client'], row['model']
        raw.append({'client': client, 'model': model, 'cost': row['cost'],
                    **{key: row[key] for key in TOKEN_FIELDS}})
        if client in ('lmstudio', 'unsloth'):
            reasoning = row['reasoning']
            expected[client]['tokens'] += reasoning
            expected[client]['output'] += reasoning
            expected[client]['models'][model] += reasoning
    return {'javis': javis, 'expected': expected, 'scanner_rows': raw}


def pricing(port, secret, process):
    def ready():
        today = periods(port, secret).get('today', {})
        if 'clientModels' not in today:
            return None
        result = {key: {'usd': today['clientCosts'].get(key, 0),
                        'unpriced': today['clientUnpricedTokens'].get(key, 0)}
                  for key in ('cherrystudio', 'lmstudio', 'mimo', 'unsloth')}
        assert result['cherrystudio'] == {'usd': 0.01, 'unpriced': 44}, result
        assert result['lmstudio'] == {'usd': 0, 'unpriced': 0}, result
        assert abs(result['mimo']['usd'] - 0.08) < 1e-9 and result['mimo']['unpriced'] == 0, result
        assert result['unsloth'] == {'usd': 0, 'unpriced': 15}, result
        return result
    return repeat_until(ready, 'desktop pricing and unpriced tokens', process, timeout=40)


def replay(root, exe, scanner, ref):
    _, env = roots_and_settings(root)
    home, xdg = (Path(env[key]) for key in ('HOME', 'XDG_DATA_HOME'))
    lm_home, unsloth_home = (root / folder for folder in ('LM Studio override', 'Unsloth override'))
    env.update(APPDATA=str(home / 'AppData/Roaming'), LM_STUDIO_HOME=str(lm_home),
               UNSLOTH_STUDIO_HOME=str(unsloth_home))
    mark = datetime.now().astimezone().replace(minute=15, second=0, microsecond=0)
    cherry_studio(Path(env['APPDATA']) / 'CherryStudio', mark)
    log = lm_home / 'server-logs/current/requests.log'
    log.parent.mkdir(parents=True)
    log.write_text(lm_response(mark, 'resp_initial', 100, 40, 30, 10), encoding='utf-8')
    mimo(xdg / 'mimocode/mimocode.db', mark)
    muse(xdg / 'muse/sessions/muse-fixture/session.jsonl', mark)
    unsloth(unsloth_home / 'studio.db', mark)
    before = reference(scanner, ref, env, mark)
    assert set(before['javis']['raw_clients']) == set(CLIENTS.split(',')), before
    assert {tool: row['tokens'] for tool, row in before['expected'].items()} == {
        'cherrystudio': 1244, 'lmstudio': 140, 'mimo': 111, 'muse': 123, 'unsloth': 182,
    }, before

    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    cmd = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        result = {'usage': compare_hub(port, secret, before['expected'], process)}
        result['pricing'] = pricing(port, secret, process)
        started = time.perf_counter()
        with log.open('a', encoding='utf-8') as stream:
            stream.write(lm_response(mark, 'resp_live_update', 40, 13, 10, 5))
        expected = deepcopy(before['expected'])
        lm = expected['lmstudio']
        lm['tokens'] += 53
        lm['output'] += 13
        lm['cacheRead'] += 10
        lm['models']['local-fixture-model'] += 53
        result['after_update'] = compare_hub(port, secret, expected, process)
        result['write_to_updated_hub_ms'] = round((time.perf_counter() - started) * 1000, 1)
        after = reference(scanner, ref, env, mark)
        assert result['after_update'] == after['expected']
        result['pricing_after_update'] = pricing(port, secret, process)
        send_command(process, 'quit')
        process.wait(timeout=15)
        return {'rust': result, 'reference': before, 'reference_after_update': after}

    return run_app(root, env, cmd, collect, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe, scanner, ref = (path.resolve(strict=True) for path in (args.exe, args.scanner, args.reference))
    scanner_hash = hashlib.sha256(scanner.read_bytes()).hexdigest()
    assert scanner_hash == SCANNER_SHA256
    relative = 'src/shared/history.js'
    source = (ref / relative).read_bytes()
    blob = hashlib.sha1(f'blob {len(source)}\0'.encode('ascii') + source).hexdigest()
    assert blob == REFERENCE_FILES[relative]
    with tempfile.TemporaryDirectory(prefix='tm-desktop-sources-') as directory:
        result = replay(Path(directory), exe, scanner, ref)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': scanner_hash, 'reference_commit': REFERENCE_HEAD,
                       'reference_history_blob': blob, 'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
