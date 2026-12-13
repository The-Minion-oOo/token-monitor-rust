"""Replay regional Windows sources and Buddy session details with isolated profiles."""

import argparse
from contextlib import closing
from copy import deepcopy
from datetime import datetime, timedelta
import hashlib
import json
from pathlib import Path
import platform
from queue import Empty
import secrets
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, repeat_until, roots_and_settings, send_command
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256, open_db, ticks
from windows_ide_sources import REFERENCE, compare_hub, instant, write
from windows_model_pricing import fetch

CLIENTS = 'codebuddy,workbuddy,qoder,qodercn,proma,catpaw,zcode'
FIELDS = ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')
CASES = (('codebuddy', 'buddy-cli'), ('codebuddy', 'buddy-extended'),
         ('codebuddy', 'buddy-signed'), ('workbuddy', 'work-native'))
FILES = {
    'src/shared/history.js': REFERENCE_FILES['src/shared/history.js'],
    'src/shared/sessionDetail.js': '0af3df2c7083ebdb5af43f1cb028eb5d511091b9',
    'src/shared/providers/codebuddy/extension.js': '012af43bdcdae58baeeacc680d0a911e3aea9643',
    'src/shared/providers/codebuddy/transcript.js': 'ee3579adaf9e38561739654f4cabfdb89cbd4cb2',
}
DETAILS = r"""
const fs = require('node:fs');
const path = require('node:path');
const {readSessionDetail} = require(path.join(process.argv[1], 'src/shared/sessionDetail.js'));
const args = JSON.parse(fs.readFileSync(0, 'utf8'));
const details = {};
for (const [client, sessionId] of args.cases) {
  const session = readSessionDetail({client, sessionId, home: args.home, env: args.env, useEnvRoots: true});
  if (!session.found) throw Error('Missing ' + client + '/' + sessionId);
  const groups = session.exchanges.filter(group => group.turns.length > 0);
  details[sessionId] = {
    groups: groups.map(group => group.turns.length),
    rows: groups.flatMap(group => group.turns.map(turn => ({
      ...turn.tokens, unavailable: turn.tokensAvailable === false,
    }))),
  };
}
console.log(JSON.stringify(details));
"""


def buddy_reply(mark, session, response, prompt, output, cached, reasoning=0, kind='message'):
    usage = {'input_tokens': prompt, 'output_tokens': output, 'total_tokens': prompt + output,
             'cache_read_input_tokens': cached, 'completion_thinking_tokens': reasoning}
    return {'type': kind, 'role': 'assistant', 'status': 'completed', 'sessionId': session,
            'timestamp': ticks(mark), 'cwd': 'C:/fixture/project',
            'providerData': {'messageId': response, 'model': 'glm-5.2'},
            'message': {'usage': usage}}


def user(mark, session, text):
    return {'type': 'message', 'role': 'user', 'sessionId': session,
            'timestamp': ticks(mark), 'content': [{'type': 'input_text', 'text': text}]}


def buddy_logs(home, mark, prior):
    code = home / '.codebuddy/projects/project'
    reply = buddy_reply(mark, 'buddy-cli', 'response-one', 100, 10, 20, 3, kind='function_call')
    reply['name'] = 'read'
    duplicate = buddy_reply(mark + timedelta(seconds=1), 'buddy-cli', 'response-one', 100, 12, 20, 3)
    missing = {'type': 'function_call', 'sessionId': 'buddy-cli', 'name': 'write',
               'timestamp': ticks(mark), 'providerData': {'messageId': 'response-without-usage'}}
    write(code / 'buddy-cli.jsonl',
          [user(mark, 'buddy-cli', 'Review the generated sample'), reply, duplicate, missing], lines=True)
    signed = buddy_reply(mark, 'buddy-signed', 'signed-counter', 3, 2, 4)
    signed['providerData']['model'] = 'glm-4.7'
    write(code / 'buddy-signed.jsonl', [signed], lines=True)
    write(code / 'buddy-previous.jsonl', [buddy_reply(prior, 'buddy-previous', 'prior-reply', 10, 7, 0)], lines=True)
    work = home / '.workbuddy-ai/projects/project/work-native.jsonl'
    text = '<system-reminder>Workspace context</system-reminder><user_query>Check this request</user_query>'
    write(work, [user(mark, 'work-native', text),
          buddy_reply(mark, 'work-native', 'work-reply', 35, 10, 7, 2)], lines=True)
    with closing(open_db(home / '.workbuddy/workbuddy.db')) as db, db:
        db.executescript('''
            CREATE TABLE sessions (id TEXT PRIMARY KEY, cwd TEXT, model TEXT);
            CREATE TABLE session_usage (session_id TEXT PRIMARY KEY, used INTEGER,
                                        size INTEGER, updated_at INTEGER, credit_json TEXT);
        ''')
        db.execute('INSERT INTO sessions VALUES (?, ?, ?)', ('work-legacy', 'C:/fixture/legacy', 'glm-5.2'))
        db.execute('INSERT INTO session_usage VALUES (?, ?, ?, ?, ?)',
                   ('work-legacy', 21, 1000, ticks(mark), '{}'))
    return work


def codebuddy_extension(home, mark):
    base = home / 'AppData/Local/CodeBuddyExtension'
    log = base / 'Logs/VSCode/requests.log'
    log.parent.mkdir(parents=True)
    stamp = mark.strftime('%Y-%m-%d %H:%M:%S')
    usage = {'inputTokens': 40, 'outputTokens': 10, 'totalTokens': 50, 'cacheTokens': 12,
             'cachedMissTokens': 28, 'completionThinkingTokens': 4}
    log.write_text(f'{stamp}.000 [info] [CraftInvokableAgent] [buddy-extended] Model prepared: GLM (glm-5.2)\n'
                   f'{stamp}.100 [info] [AgentReporter] [buddy-extended] Agent execution successful with usage: '
                   + json.dumps(usage) + '\n', encoding='utf-8')
    conversation = base / 'Data/install/VSCode/host/history/project/conversation'
    write(conversation / 'index.json',
          {'requests': [{'id': 'request-one', 'messages': ['user-message'], 'startedAt': ticks(mark), 'usage': usage}]})
    write(conversation / 'messages/user-message.json',
          {'id': 'user-message', 'role': 'user', 'createdAt': ticks(mark),
           'message': json.dumps({'content': [{'type': 'text', 'text': 'Internal wrapper'}]}),
           'extra': json.dumps({'traceId': 'buddy-extended',
                                'sourceContentBlocks': [{'text': 'Extension request preview'}]})})


def qoder(path, mark, session, amount):
    write(path, [{'type': 'assistant', 'sessionId': session, 'cwd': 'C:/fixture/workspace',
                  'timestamp': instant(mark), 'message': {'id': session + '-reply', 'model': 'claude-sonnet-4',
                    'usage': {'input_tokens': amount, 'cache_read_input_tokens': 6, 'output_tokens': 8}}}], lines=True)


def proma(home, mark):
    write(home / '.proma/agent-sessions/workspace.jsonl',
          [{'type': 'assistant', 'uuid': 'proma-fixture', 'session_id': 'proma-session',
            '_createdAt': ticks(mark), 'message': {'id': 'proma-fixture-reply', 'model': 'claude-sonnet-4',
                'usage': {'input_tokens': 23, 'output_tokens': 6, 'cache_read_input_tokens': 4}}}], lines=True)


def zcode(home, mark):
    write(home / '.zcode/projects/project/session.jsonl',
          [{'role': 'assistant', 'sessionId': 'zcode-log', 'timestamp': instant(mark), 'model': 'glm-5.2',
            'content': 'Sample response',
            'usage': {'input_tokens': 30, 'output_tokens': 13, 'input_cache_read': 7}}], lines=True)
    with closing(open_db(home / '.zcode/cli/db/db.sqlite')) as db, db:
        db.executescript('''
            CREATE TABLE model_usage (
              id TEXT PRIMARY KEY, session_id TEXT, turn_id TEXT, model_id TEXT, started_at INTEGER,
              completed_at INTEGER, duration_ms INTEGER, input_tokens INTEGER, output_tokens INTEGER,
              reasoning_tokens INTEGER, cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER,
              computed_total_tokens INTEGER, agent TEXT, mode TEXT);
            CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, path TEXT);
        ''')
        db.execute('INSERT INTO session VALUES (?, ?, ?)', ('zcode-db', 'C:/fixture/project', 'C:/fixture/zcode'))
        db.execute('''INSERT INTO model_usage (id, session_id, turn_id, model_id, started_at, completed_at,
                     duration_ms, input_tokens, output_tokens, reasoning_tokens)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)''',
                   ('zcode-db-reply', 'zcode-db', 'turn-one', 'glm-5.2', ticks(mark), ticks(mark) + 500, 500, 10, 7, 2))


def catpaw(home, mark, prior):
    path = home / 'AppData/Roaming/catpaw-moon/catpaw-memory-fixture.db'
    with closing(open_db(path)) as db, db:
        db.executescript('''
            CREATE TABLE sessions (id TEXT, extra TEXT,
              conversation_id TEXT GENERATED ALWAYS AS (json_extract(extra, '$.conversationId')) STORED);
            CREATE TABLE ui_sdk_messages (conversation_id TEXT, seq INTEGER, message_id TEXT, role TEXT,
              payload TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, schema_version INTEGER,
              PRIMARY KEY(conversation_id, seq));
        ''')
        extra = {'conversationId': 'catpaw-conversation', 'persistedModelId': '10002',
                 'persistedModelSelection': {'isAuto': False, 'modelId': '10002'}}
        db.execute('INSERT INTO sessions (id, extra) VALUES (?, ?)', ('catpaw-session', json.dumps(extra)))
        for order, date, count in ((1, prior, 20), (2, mark, 40)):
            usage = {'promptTokens': count, 'cacheReadTokens': 2, 'cacheWriteTokens': 1,
                     'completionTokens': 4, 'totalTokens': count + 7}
            payload = {'extra': {'contextInfo': {'usage': usage}}}
            db.execute('INSERT INTO ui_sdk_messages VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
                       ('catpaw-conversation', order, f'catpaw-{order}', 'assistant',
                        json.dumps(payload), ticks(date), ticks(date), 1))


def reference(scanner, ref, env, mark, directory):
    day = str(mark.date())
    scan = subprocess.run([str(scanner), '--offline', '--json', '--no-spinner', '--client', CLIENTS,
                           '--group-by', 'client,model', '--since', day, '--until', day],
                          env=env, cwd=directory, capture_output=True, check=True, timeout=35)
    aggregate = subprocess.run(['node', '-e', REFERENCE, str(ref)], input=scan.stdout,
                               capture_output=True, check=True, timeout=25)
    expected = json.loads(aggregate.stdout)
    expected.pop('kilo_cost')
    details = subprocess.run(['node', '-e', DETAILS, str(ref)],
                             input=json.dumps({'home': env['HOME'], 'env': env, 'cases': CASES}),
                             cwd=directory, capture_output=True, check=True, timeout=25, text=True)
    expected['details'] = json.loads(details.stdout)
    expected['raw_usage'] = [{key: row[key] for key in ('client', 'model', *FIELDS)}
                             for row in json.loads(scan.stdout)['entries']]
    for row in expected['raw_usage']:
        if row['client'] in ('codebuddy', 'workbuddy') and row['input'] < 0:
            # The Hub uses unsigned components. Offset the debit from cache
            # reads there, while keeping the signed value in session details.
            expected['tools'][row['client']]['cacheRead'] += row['input']
    return expected


def wait_turns(events, mark, expected):
    deadline = time.perf_counter() + 40
    last = None
    while time.perf_counter() < deadline:
        try:
            event = events.events.get(timeout=max(0.001, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(event, Exception):
            raise event
        when, record = event
        if when < mark or record.get('event') != 'turns':
            continue
        rows = []
        for row in record['rows']:
            counts = {key: row[key] for key in FIELDS}
            counts['input'] -= row.get('inputDebit', 0)
            total = sum(counts[key] for key in FIELDS[:-1])
            if row.get('reasoningSeparate'):
                total += counts['reasoning']
            rows.append({**counts, 'total': total, 'unavailable': row.get('unavailable', False)})
        last = {'rows': rows, 'groups': record['groups']}
        if record['complete'] and last == expected:
            return last
    raise TimeoutError(f'Buddy details did not match. Last rows were {last}, expected {expected}')


def replay(root, exe, scanner, ref):
    _, env = roots_and_settings(root)
    home = Path(env['HOME'])
    mark = datetime.now().astimezone().replace(minute=15, second=0, microsecond=0)
    prior = mark - timedelta(days=1)
    native = buddy_logs(home, mark, prior)
    codebuddy_extension(home, mark)
    env.update(QODER_CONFIG_DIR=str(root / 'global override'),
               TOKEN_MONITOR_QODER_CN_PROJECTS_PATH=str(root / 'CN override'))
    qoder(Path(env['QODER_CONFIG_DIR']) / 'projects/fixture/s1.jsonl', mark, 'qoder-fixture', 20)
    qoder(Path(env['TOKEN_MONITOR_QODER_CN_PROJECTS_PATH']) / 'fixture/s2.jsonl', mark, 'cn-fixture', 30)
    proma(home, mark)
    zcode(home, mark)
    catpaw(home, mark, prior)
    before = reference(scanner, ref, env, mark, root)
    assert set(before['raw_clients']) == set(CLIENTS.split(',')), before
    assert before['tools']['catpaw']['tokens'] == 47, before
    assert before['tools']['codebuddy']['tokens'] == 174, before

    def launch(expected, history_catpaw, collect_details=False):
        port, secret = port_for_run(), secrets.token_urlsafe(32)
        private_env = {**env, 'TOKEN_MONITOR_RUST_HUB_SECRET': secret}
        cmd = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']

        def collect(process):
            events = RenderEvents(process)
            result = {'usage': compare_hub(port, secret, expected, process)}

            def history():
                for day in fetch(port, secret, '/api/history').get('daily', []):
                    if day['date'] == str(prior.date()) and day['perClient'].get('codebuddy', {}).get('tokens') == 17:
                        count = day['perClient'].get('catpaw', {}).get('tokens', 0)
                        return count if count == history_catpaw else None
                return None

            result['prior_catpaw'] = repeat_until(history, 'CatPaw history selection', process, timeout=40)
            if collect_details:
                result['details'] = {}
                for _, session in CASES:
                    start = time.perf_counter()
                    send_command(process, f'open-session {session}')
                    result['details'][session] = wait_turns(events, start, before['details'][session])

                update = buddy_reply(mark + timedelta(seconds=2), 'work-native', 'work-live', 10, 4, 2, 1)
                start = time.perf_counter()
                with native.open('a', encoding='utf-8') as stream:
                    stream.write(json.dumps(update) + '\n')
                updated = deepcopy(before['tools'])
                work = updated['workbuddy']
                work['tokens'] += 15
                work['output'] += 5
                work['cacheRead'] += 2
                work['models']['glm-5.2'] += 15
                result['after_update'] = compare_hub(port, secret, updated, process)
                result['write_to_updated_hub_ms'] = round((time.perf_counter() - start) * 1000, 1)
                after = reference(scanner, ref, env, mark, root)
                assert after['tools'] == result['after_update']
                result['work_updated_details'] = wait_turns(events, start, after['details']['work-native'])
            send_command(process, 'quit')
            process.wait(timeout=15)
            return result

        return run_app(root, private_env, cmd, collect, True)

    profile = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'collection.json'
    without_catpaw = {tool: row for tool, row in before['tools'].items() if tool != 'catpaw'}
    initial = launch(without_catpaw, 0)
    write(profile, {'catpaw': True})
    enabled = launch(before['tools'], 27, True)
    write(profile, {'catpaw': False})
    disabled = launch({tool: row for tool, row in enabled['after_update'].items() if tool != 'catpaw'}, 0)
    return {'reference': before, 'default': initial, 'enabled': enabled, 'disabled': disabled}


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
    for relative, expected in FILES.items():
        content = (ref / relative).read_bytes()
        assert hashlib.sha1(f'blob {len(content)}\0'.encode('ascii') + content).hexdigest() == expected, relative
    with tempfile.TemporaryDirectory(prefix='tm-regional-sources-') as directory:
        result = replay(Path(directory), exe, scanner, ref)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': scanner_hash, 'reference_commit': REFERENCE_HEAD,
                       'reference_blobs': FILES, 'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
