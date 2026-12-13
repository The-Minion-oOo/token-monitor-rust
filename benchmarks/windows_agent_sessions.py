"""Compare four agent sources and their supported session details on Windows."""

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
from windows_baseline import RenderEvents, port_for_run, roots_and_settings, send_command
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256, open_db, ticks
from windows_ide_sources import REFERENCE, compare_hub, instant, write

CLIENTS = ('pi', 'omp', 'senpi', 'openclaw')
TOKEN_FIELDS = ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')
FILES = {
    'src/shared/history.js': REFERENCE_FILES['src/shared/history.js'],
    'src/shared/sessionDetail.js': '0af3df2c7083ebdb5af43f1cb028eb5d511091b9',
    'src/shared/sessionFiles.js': 'dbce9aa3c46d0f24f59f7cb018c7eba749882abd',
    'src/shared/providers/senpi/paths.js': '431e77d7b3a4dd1fd184829fe913732ceb33f34b',
}
DETAILS = r"""
const fs = require('node:fs');
const path = require('node:path');
const {readSessionDetail} = require(path.join(process.argv[1], 'src/shared/sessionDetail.js'));
const args = JSON.parse(fs.readFileSync(0, 'utf8'));
const details = {};
for (const [client, sessionId] of args.sessions) {
  const result = readSessionDetail({client, sessionId, home: args.home, env: args.env, useEnvRoots: true});
  if (!result.found) throw Error('Missing ' + client + '/' + sessionId);
  details[sessionId] = {
    groups: result.exchanges.map(group => group.turns.length),
    reply_counts: result.exchanges.map(group => group.turnCount),
    rows: result.exchanges.flatMap(group => group.turns.map(turn => ({
      ...turn.tokens, operation: turn.type || null,
    }))),
  };
}
console.log(JSON.stringify(details));
"""


def usage(input_tokens, output, read=0, written=0, reasoning=0):
    return dict(input=input_tokens, output=output, cacheRead=read, cacheWrite=written,
                reasoning=reasoning, totalTokens=input_tokens + output + read + written)


def message(mark, key, role, content=None, counts=None, model='gpt-5.4'):
    record = {'role': role}
    if content is not None:
        record['content'] = content
    if counts is not None:
        record.update(usage=counts, model=model, provider='openai')
    return {'type': 'message', 'timestamp': instant(mark), 'id': key, 'message': record}


def start(mark, key, project):
    return {'type': 'session', 'version': 3, 'id': key, 'timestamp': instant(mark), 'cwd': str(project)}


def simple(mark, key, project, counts):
    return [start(mark, key, project), message(mark, key + '-q', 'user', 'Sample prompt'),
            message(mark, key + '-a', 'assistant', counts=counts)]


def agents(home, root, mark):
    project = root / 'sample project'
    omp_path = home / '.omp/agent/sessions/project/worker/one/two/three/four/five/2-worker.jsonl'
    pi_path = home / '.pi/agent/sessions/project/2026-01-01T00-00-00_pi-fixture.jsonl'
    omo_path = home / '.omo/agent/sessions/project/omo-fixture.jsonl'
    child_state = root / 'custom task state'
    child_path = child_state / 'children/task/sessions/omo-child.jsonl'
    legacy_path = home / '.senpi/agent/sessions/project/legacy-fixture.jsonl'

    first = usage(20, 12, 6, 4, 5) | {'cost': {'total': 0.02}}
    operations = [
        message(mark, 'pi-tool', 'toolResult', counts=usage(4, 1)),
        {'type': 'compaction', 'id': 'pi-compact', 'timestamp': instant(mark),
         'usage': usage(6, 3, reasoning=2) | {'cost': {'total': 0.01}}},
        {'type': 'branch_summary', 'id': 'pi-branch', 'timestamp': instant(mark), 'usage': usage(4, 2)},
        {'type': 'usage', 'kind': 'cache_warm', 'id': 'pi-cache', 'timestamp': instant(mark),
         'model': 'gpt-5.4', 'provider': 'openai', 'usage': usage(0, 0, 8, 2)},
    ]
    reply = message(mark, 'pi-a', 'assistant', [{'type': 'toolCall', 'name': 'read'}], first)
    write(pi_path, [start(mark, 'pi-fixture', project),
          message(mark, 'pi-q', 'user', [{'type': 'text', 'text': 'Inspect the sample'}]),
          reply, *operations, message(mark, 'pi-second-q', 'user', [{'type': 'image'}]),
          message(mark, 'pi-second-a', 'assistant', counts=usage(10, 6))], lines=True)
    pi_path.write_bytes(b'\xef\xbb\xbf' + pi_path.read_bytes())
    write(omp_path, [{'type': 'title', 'title': 'Nested worker'},
          *simple(mark, 'omp-fixture', project, usage(11, 9))], lines=True)
    write(omo_path, simple(mark, 'omo-fixture', project, usage(14, 9)), lines=True)
    write(legacy_path, simple(mark, 'legacy-fixture', project, usage(5, 3)), lines=True)
    write(child_path, simple(mark, 'omo-child', project, usage(14, 8)), lines=True)
    directory = project / '.omo'
    directory.mkdir(parents=True)
    (directory / 'omo.jsonc').write_text(
        '{// task state\n "task": {"state_dir": ' + json.dumps(str(child_state)) + ',},}', encoding='utf-8')

    claw_path = home / '.clawdbot/agents/main/sessions/claw-legacy.jsonl'
    recorded = usage(10, 8, 3, 2)
    recorded.pop('reasoning')
    recorded['reasoningTokens'] = 5
    claw = message(mark, 'claw-reply', 'assistant', counts=recorded)
    claw['message']['timestamp'] = ticks(mark)
    write(claw_path, [start(mark, 'claw-legacy', project), claw], lines=True)
    db_path = home / '.openclaw/agents/main/agent/openclaw-agent.sqlite'
    db_record = message(mark, 'claw-sqlite-reply', 'assistant', counts=usage(13, 4))
    db_record['message']['timestamp'] = ticks(mark)
    with closing(open_db(db_path)) as db, db:
        db.execute('CREATE TABLE transcript_events (session_id TEXT, seq INTEGER, event_json TEXT, created_at INTEGER)')
        db.execute('INSERT INTO transcript_events VALUES (?, ?, ?, ?)',
                   ('claw-sqlite', 0, json.dumps(db_record), ticks(mark)))
    return child_path


def reference(ref, scanner, env, root, mark, sessions):
    day = str(mark.date())
    scan = subprocess.run([str(scanner), '--offline', '--json', '--no-spinner', '--client', ','.join(CLIENTS),
                           '--group-by', 'client,model', '--since', day, '--until', day],
                          env=env, cwd=root, capture_output=True, check=True, timeout=30)
    normalized = subprocess.run(['node', '-e', REFERENCE, str(ref)], input=scan.stdout,
                                capture_output=True, check=True, timeout=25)
    javis = json.loads(normalized.stdout)
    javis.pop('kilo_cost')
    raw = json.loads(scan.stdout)['entries']
    expected = deepcopy(javis['tools'])
    for row in raw:
        if row['client'] == 'openclaw':
            reasoning = row['reasoning']
            expected['openclaw']['tokens'] += reasoning
            expected['openclaw']['output'] += reasoning
            expected['openclaw']['models'][row['model']] += reasoning
    details = subprocess.run(['node', '-e', DETAILS, str(ref)],
                             input=json.dumps(dict(home=env['HOME'], env=env, sessions=sessions)),
                             cwd=root, capture_output=True, check=True, timeout=25, text=True)
    rows = []
    for row in raw:
        if row['client'] == 'openclaw':
            rows.append({'model': row['model'], **{key: row[key] for key in TOKEN_FIELDS}})
    return {'usage': javis['tools'], 'expected': expected, 'details': json.loads(details.stdout),
            'openclaw_scanner_fields': rows}


def turns(events, mark, expected):
    until = time.perf_counter() + 45
    while time.perf_counter() < until:
        try:
            item = events.events.get(timeout=max(0.001, until - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        timestamp, event = item
        if timestamp < mark or event.get('event') != 'turns':
            continue
        rows = []
        for row in event['rows']:
            main = {key: row[key] for key in TOKEN_FIELDS}
            rows.append({**main, 'total': sum(main[key] for key in TOKEN_FIELDS[:-1]),
                         'operation': row.get('operation')})
        normalized = {'rows': rows, 'groups': event['groups'], 'reply_counts': event['reply_counts']}
        if event['complete'] and normalized == expected:
            return normalized
    raise TimeoutError(f'Rust session details did not match {expected}')


def replay(root, exe, scanner, ref):
    _, env = roots_and_settings(root)
    home = Path(env['HOME'])
    mark = datetime.now().astimezone().replace(minute=0, second=0, microsecond=0)
    child = agents(home, root, mark)
    cases = (('pi', 'pi-fixture'), ('omp', 'omp-fixture'), ('senpi', 'omo-fixture'),
             ('senpi', 'legacy-fixture'), ('senpi', 'omo-child'))
    before = reference(ref, scanner, env, root, mark, cases)
    assert before['usage']['openclaw']['tokens'] == 35, before
    assert before['expected']['openclaw']['tokens'] == 40, before
    assert before['details']['pi-fixture']['reply_counts'] == [1, 1]
    assert before['details']['pi-fixture']['groups'] == [5, 1]

    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    cmd = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        events = RenderEvents(process)
        result = {'usage': compare_hub(port, secret, before['expected'], process), 'details': {}}
        for _, session in cases:
            started = time.perf_counter()
            send_command(process, f'open-session {session}')
            result['details'][session] = turns(events, started, before['details'][session])

        update = message(mark + timedelta(seconds=2), 'child-live', 'assistant', counts=usage(3, 4))
        started = time.perf_counter()
        with child.open('a', encoding='utf-8') as stream:
            stream.write(json.dumps(update) + '\n')
        expected = deepcopy(before['expected'])
        expected['senpi']['tokens'] += 7
        expected['senpi']['output'] += 4
        expected['senpi']['models']['gpt-5.4'] += 7
        result['after_update'] = compare_hub(port, secret, expected, process)
        result['write_to_updated_hub_ms'] = round((time.perf_counter() - started) * 1000, 1)
        after = reference(ref, scanner, env, root, mark, cases)
        assert after['expected'] == result['after_update']
        result['child_after_update'] = turns(events, started, after['details']['omo-child'])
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
    for relative, expected in FILES.items():
        content = (ref / relative).read_bytes()
        checksum = hashlib.sha1(f'blob {len(content)}\0'.encode('ascii') + content).hexdigest()
        assert checksum == expected, relative
    with tempfile.TemporaryDirectory(prefix='tm-agent-sessions-') as directory:
        result = replay(Path(directory), exe, scanner, ref)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': scanner_hash, 'reference_commit': REFERENCE_HEAD,
                       'reference_blobs': FILES, 'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
