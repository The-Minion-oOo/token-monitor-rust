"""Replay IDE and extension usage through the packaged Windows scanner."""

import argparse
from contextlib import closing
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
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256, open_db, reply, ticks
from windows_model_pricing import fetch, periods


CLIENTS = 'copilot,cline,kilo,kilocode,zed,kiro,antigravity,antigravity-cli,antigravity-extension'
TOOLS = {'copilot', 'cline', 'kilo', 'zed', 'kiro', 'antigravity'}
REFERENCE = '''
const fs = require('node:fs');
const path = require('node:path');
const {normalizeTokscaleClientName, normalizeTokscaleModelNameForClient, sumTokens, sumOutputTokens} =
  require(path.join(process.argv[1], 'src/shared/history.js'));
const {entries} = JSON.parse(fs.readFileSync(0));
const total = {};
for (const row of entries) {
  const client = normalizeTokscaleClientName(row.client);
  const counts = total[client] ||= {tokens: 0, output: 0, cacheRead: 0, models: {}};
  const model = normalizeTokscaleModelNameForClient(row.model, row.client);
  const tokens = sumTokens(row, row.client);
  counts.tokens += tokens;
  counts.output += sumOutputTokens(row, row.client);
  counts.cacheRead += row.cacheRead;
  counts.models[model] = (counts.models[model] || 0) + tokens;
}
const kiloCost = entries.filter(row => normalizeTokscaleClientName(row.client) === 'kilo')
  .reduce((sum, row) => sum + row.cost, 0);
console.log(JSON.stringify({tools: total, kilo_cost: Number(kiloCost.toFixed(6)),
  raw_clients: [...new Set(entries.map(row => row.client))].sort()}));
'''


def write(path, value, *, lines=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    text = '\n'.join(map(json.dumps, value)) + '\n' if lines else json.dumps(value)
    temporary = path.with_suffix('.tmp')
    temporary.write_text(text, encoding='utf-8')
    temporary.replace(path)


def instant(mark):
    return mark.astimezone(timezone.utc).isoformat().replace('+00:00', 'Z')


def copilot_otel(home, today):
    span = {'type': 'span', 'traceId': 'fixture-cli-trace', 'spanId': 'fixture-cli-span',
            'name': 'chat gpt-5.4', 'endTime': [int(today.timestamp()), 9000000],
            'attributes': {'gen_ai.operation.name': 'chat', 'gen_ai.response.model': 'gpt-5.4',
                           'gen_ai.usage.input_tokens': 40, 'gen_ai.usage.output_tokens': 9,
                           'gen_ai.usage.cache_read.input_tokens': 10}}
    write(home / '.copilot/otel/fixture.jsonl', [span, span], lines=True)


def copilot(home, vscode, today):
    copilot_otel(home, today)
    session = '6d45d621-c8fc-4bde-85fa-0dc9be44af61.jsonl'
    request = {'requestId': 'fixture-vscode', 'timestamp': ticks(today), 'modelId': 'copilot/auto',
               'completionTokens': 11, 'promptTokens': 61,
               'result': {'metadata': {'outputTokens': 11, 'promptTokens': 61, 'resolvedModel': 'gpt-5.4'}}}
    initial = {'kind': 0, 'v': {'version': 3, 'requests': [request]}}
    newer = {'kind': 1, 'k': ['requests', 0, 'completionTokens'], 'v': 12}
    write(vscode / 'workspaceStorage/fixture/chatSessions' / session, [initial, newer], lines=True)
    write(vscode / 'globalStorage/emptyWindowChatSessions' / session, [initial, newer], lines=True)


def extension_request(mark, input_tokens, output, read, write_cache, cost):
    counts = {'cost': cost, 'tokensIn': input_tokens, 'tokensOut': output, 'cacheReads': read,
              'cacheWrites': write_cache, 'apiProtocol': 'anthropic', 'modelId': 'claude-sonnet-4'}
    return {'type': 'say', 'say': 'api_req_started', 'ts': ticks(mark), 'text': json.dumps(counts)}


def extension_task(root, name, mark, counts):
    folder = root / name
    event = extension_request(mark, *counts)
    target = folder / 'ui_messages.json'
    write(target, [event])
    (folder / 'api_conversation_history.json').write_text(
        '<environment_details><model>claude-sonnet-4</model></environment_details>', encoding='utf-8')
    return target, event


def cline(home, vscode, today, prior):
    extension = vscode / 'globalStorage/saoudrizwan.claude-dev/tasks'
    target, event = extension_task(extension, 'cline-current', today, (40, 15, 7, 3, 0.05))
    extension_task(extension, 'cline-prior', prior, (10, 6, 1, 3, 0.01))
    folder = home / '.cline/data/sessions/cline-cli-fixture'
    write(folder / 'cline-cli-fixture.json', {'session_id': 'cline-cli-fixture', 'provider': 'cline-pass',
                                             'model': 'cline-pass/glm-5.2', 'workspace_root': 'C:/fixture/project'})
    write(folder / 'cline-cli-fixture.messages.json', {'sessionId': 'cline-cli-fixture', 'messages': [
        {'id': 'cline-cli-reply', 'role': 'assistant', 'ts': ticks(today),
         'modelInfo': {'id': 'cline-pass/glm-5.2', 'provider': 'cline-pass'},
         'metrics': {'inputTokens': 92, 'outputTokens': 19, 'cacheReadTokens': 20,
                     'cacheWriteTokens': 7, 'cost': 0.02}}]})
    return target, event


def kilo(xdg, vscode, today):
    extension_task(vscode / 'globalStorage/kilocode.kilo-code/tasks', 'kilo-extension', today,
                   (110, 18, 15, 10, 0.12))
    with closing(open_db(xdg / 'kilo/kilo.db')) as db, db:
        db.execute('CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, data TEXT NOT NULL)')
        counts = reply(ticks(today), 120, 20, 3, 10, 5, 0.25)
        counts.update(id='kilo-cli-reply', modelID='claude-sonnet-4', providerID='anthropic')
        db.execute('INSERT INTO message VALUES (?, ?, ?)', ('kilo-cli-reply', 'kilo-cli-fixture', json.dumps(counts)))


def zed(xdg, today):
    with closing(open_db(xdg / 'zed/threads/threads.db')) as db, db:
        db.execute('CREATE TABLE threads (id TEXT PRIMARY KEY, summary TEXT, updated_at TEXT, data_type TEXT, '
                   'data BLOB, parent_id TEXT, folder_paths TEXT, folder_paths_order TEXT, created_at TEXT)')
        for name, provider in (('hosted', 'zed.dev'), ('external', 'anthropic')):
            payload = {'version': '0.3.0', 'title': name, 'messages': [], 'updated_at': instant(today),
                       'request_token_usage': {'request': {'input_tokens': 45, 'output_tokens': 11,
                                                          'cache_creation_input_tokens': 2, 'cache_read_input_tokens': 5}},
                       'cumulative_token_usage': {'input_tokens': 990, 'output_tokens': 990},
                       'model': {'provider': provider, 'model': 'claude-sonnet-4-5'}, 'imported': False}
            db.execute('INSERT INTO threads VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)',
                       (name, name, instant(today), 'json', json.dumps(payload).encode(),
                        None, None, None, instant(today)))


def kiro(home, roaming, today):
    base = home / '.kiro/sessions/cli/kiro-fixture'
    write(base.with_suffix('.json'), {'session_id': 'kiro-cli-fixture', 'cwd': 'C:/fixture/workspace',
                                     'session_state': {'rts_model_state': {'model_info': {'model_id': 'claude-sonnet-4-5'}},
                                                       'conversation_metadata': {'user_turn_metadatas': [
        {'input_token_count': 80, 'output_token_count': 12, 'turn_duration': 123,
         'end_timestamp': today.timestamp(), 'total_request_count': 1, 'message_ids': ['prompt', 'reply']}]}}})
    write(base.with_suffix('.jsonl'), [
        {'version': 'v1', 'kind': 'Prompt', 'data': {'message_id': 'prompt',
            'content': [{'kind': 'text', 'data': 'Check this fixture.'}], 'meta': {'timestamp': today.timestamp()}}},
        {'version': 'v1', 'kind': 'AssistantMessage', 'data': {'message_id': 'reply',
            'content': [{'kind': 'text', 'data': 'Confirmed the local record.'}]}},
    ], lines=True)
    write(roaming / 'Kiro/User/globalStorage/kiro.kiroagent/fixture/execution.chat', {'model': 'auto',
          'messages': [{'role': 'user', 'content': 'Check this thread.'},
                       {'role': 'assistant', 'content': 'I checked the local record.'}]})


def varint(number):
    encoded = bytearray()
    while number > 127:
        encoded.append(128 | (number & 127))
        number >>= 7
    encoded.append(number)
    return bytes(encoded)


def proto(field, value):
    if isinstance(value, bytes):
        return varint((field << 3) | 2) + varint(len(value)) + value
    return varint(field << 3) + varint(value)


def write_antigravity_db(path, responses):
    with closing(open_db(path)) as db, db:
        db.execute('CREATE TABLE gen_metadata (idx INTEGER, data BLOB, size INTEGER)')
        for index, (name, values) in enumerate(responses):
            prompt, cache, reasoning, output = values
            usage = b''.join(proto(field, value) for field, value in
                             ((1, 1132), (2, prompt), (5, cache), (9, reasoning), (10, output), (11, name.encode())))
            blob = proto(1, proto(4, usage) + proto(19, b'gemini-flash-worker-agy'))
            db.execute('INSERT INTO gen_metadata VALUES (?, ?, ?)', (index, blob, len(blob)))


def antigravity(home, roaming, today):
    cache = roaming / 'tokscale/antigravity-cache/sessions/fixture.jsonl'
    write(cache, [{'type': 'session_meta', 'sessionId': 'ag-cache', 'modelId': 'claude-sonnet-4.6',
                   'timestamp': ticks(today), 'version': 2},
                  {'type': 'usage', 'sessionId': 'ag-cache', 'timestamp': ticks(today), 'input': 30,
                   'output': 12, 'cacheRead': 2, 'cacheWrite': 1, 'reasoning': 3,
                   'responseId': 'ag-cache-turn'}], lines=True)
    cli = ('ag-cli-turn', (500, 16000, 40, 300))
    ext = ('ag-extension-turn', (210, 6000, 20, 100))
    write_antigravity_db(home / '.gemini/antigravity-cli/conversations/b3bbd900-0f97-4e29-bcd5-e042a7a3a851.db', [cli, cli])
    write_antigravity_db(home / '.gemini/antigravity/conversations/afd67648-6b88-4b7a-a710-4d78861486d8.db', [ext])


def compare_reference(scanner, ref, env, date):
    result = subprocess.check_output([str(scanner), '--offline', '--json', '--no-spinner', '--client', CLIENTS,
                                      '--group-by', 'client,model', '--since', str(date), '--until', str(date)], env=env, timeout=40)
    compared = subprocess.run(['node', '-e', REFERENCE, str(ref)], input=result, capture_output=True, check=True, timeout=20)
    return json.loads(compared.stdout)


def compare_hub(port, secret, expected, process):
    def ready():
        today = periods(port, secret).get('today', {})
        if today.get('totalTokens') != sum(row['tokens'] for row in expected.values()) or 'clientModels' not in today:
            return None
        result = {tool: {'tokens': today['clients'].get(tool, 0), 'output': today['clientOutputs'].get(tool, 0),
                         'cacheRead': today['clientCacheReads'].get(tool, 0), 'models': today['clientModels'][tool]}
                  for tool in expected}
        assert result == expected, (result, expected)
        return result
    return repeat_until(ready, 'IDE usage and models', process, timeout=45)


def replay(root, exe, scanner, ref):
    _, env = roots_and_settings(root)
    env.pop('TOKSCALE_CONFIG_DIR')
    separate_profile = root / 'windows profile'
    separate_profile.mkdir()
    env['USERPROFILE'] = str(separate_profile)
    home, roaming, xdg = (Path(env[key]) for key in ('HOME', 'APPDATA', 'XDG_DATA_HOME'))
    vscode = roaming / 'Code/User'
    today = datetime.now().astimezone().replace(minute=0, second=0, microsecond=0)
    prior = today - timedelta(days=1)
    copilot(home, vscode, today)
    cline_log, cline_seed = cline(home, vscode, today, prior)
    kilo(xdg, vscode, today)
    zed(xdg, today)
    kiro(home, roaming, today)
    antigravity(home, roaming, today)

    reference_env = {**env, 'TOKSCALE_CONFIG_DIR': str(roaming / 'tokscale')}
    baseline = compare_reference(scanner, ref, reference_env, today.date())
    earlier = compare_reference(scanner, ref, reference_env, prior.date())
    assert set(baseline['tools']) == TOOLS and set(baseline['raw_clients']) == set(CLIENTS.split(',')), baseline
    assert baseline['kilo_cost'] == 0.12, baseline
    assert earlier['tools']['cline']['tokens'] == 20, earlier
    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    cmd = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        events = RenderEvents(process)
        rust = {'today': compare_hub(port, secret, baseline['tools'], process)}
        period = periods(port, secret)['today']
        rust['kilo_cost'] = period['clientCosts']['kilo']
        assert abs(rust['kilo_cost'] - baseline['kilo_cost']) < 1e-6, rust
        rust['kilo_unpriced_tokens'] = period['clientUnpricedTokens']['kilo']
        assert rust['kilo_unpriced_tokens'] == 155, rust

        def old_day():
            for day in fetch(port, secret, '/api/history').get('daily', []):
                if day['date'] == str(prior.date()) and day['tokens'] == 20:
                    return day['perClient']['cline']['tokens']
            return None

        rust['prior_day_cline'] = repeat_until(old_day, 'Cline history from the previous day', process, timeout=45)
        send_command(process, 'search Kilo')
        events.wait(0, sessions={'matches': 2})
        rust['kilo_sessions'] = 2
        started = time.perf_counter()
        write(cline_log, [cline_seed, extension_request(today + timedelta(seconds=1), 11, 7, 3, 1, 0.02)])
        expected = json.loads(json.dumps(baseline['tools']))
        expected['cline']['tokens'] += 22
        expected['cline']['output'] += 7
        expected['cline']['cacheRead'] += 3
        expected['cline']['models']['claude-sonnet-4'] += 22
        rust['after_update'] = compare_hub(port, secret, expected, process)
        rust['write_to_updated_hub_ms'] = round((time.perf_counter() - started) * 1000, 1)
        after = compare_reference(scanner, ref, reference_env, today.date())
        assert rust['after_update'] == after['tools']
        return {'rust': rust, 'reference_today': baseline, 'reference_prior': earlier, 'reference_after_update': after}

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
    path = 'src/shared/history.js'
    data = (ref / path).read_bytes()
    blob = hashlib.sha1(f'blob {len(data)}\0'.encode('ascii') + data).hexdigest()
    assert blob == REFERENCE_FILES[path]
    with tempfile.TemporaryDirectory(prefix='tm-ide-sources-') as directory:
        result = replay(Path(directory), exe, scanner, ref)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': scanner_hash, 'reference_commit': REFERENCE_HEAD,
                       'reference_history_blob': blob, 'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
