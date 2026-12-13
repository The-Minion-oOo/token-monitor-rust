"""Compare CLI archives, local sessions and usage with the pinned Windows scanner."""

import argparse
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

import zstandard

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, roots_and_settings, send_command
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256, ticks
from windows_ide_sources import REFERENCE, compare_hub, instant, write
from windows_model_pricing import periods

CLIENTS = 'commandcode,reasonix,dsh,devin-cli,devin-desktop,fx'
FIELDS = ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')
FILES = {
    'src/shared/history.js': REFERENCE_FILES['src/shared/history.js'],
    'src/shared/providers/dsh/sessionDetail.js': '007f6351255d34d75606d212ab21fc4bc1ca37c0',
    'src/shared/providers/dsh/transcriptReader.js': '1030b5b3bd9ab0d6b7db64d48761128dbe8b6a28',
    'src/shared/providers/reasonix/sessionDetail.js': 'ec6b1183a3acd180f57a1352746366c29f1fe705',
}
DETAILS = r"""
const fs = require('node:fs');
const path = require('node:path');
const ref = process.argv[1];
const {readDshSessionDetail} = require(path.join(ref, 'src/shared/providers/dsh/sessionDetail.js'));
const {readReasonixSessionEvents} = require(path.join(ref, 'src/shared/providers/reasonix/sessionDetail.js'));
const {groupEvents} = require(path.join(ref, 'src/shared/sessionDetail.js'));
const args = JSON.parse(fs.readFileSync(0, 'utf8'));
function rows(exchanges) {
  const groups = exchanges.filter(group => group.turns.length > 0);
  return {
    groups: groups.map(group => group.turns.length),
    replies: groups.map(group => group.turnCount),
    rows: groups.flatMap(group => group.turns.map(turn => ({
      ...turn.tokens, unavailable: turn.tokensAvailable === false,
      operation: ['compaction-summary', 'assistant-attempt'].includes(turn.type) ? turn.type : null,
    }))),
  };
}
(async () => {
  const dsh = await readDshSessionDetail({sessionId:'dsh-current', sessionsRoot:args.dshRoot, period:'total'});
  if (!dsh.found) throw Error('Missing compressed DeepSeek Harness session');
  const results = {'dsh-current': rows(dsh.exchanges)};
  for (const id of ['rx-events', 'rx-snapshot']) {
    const reasonix = readReasonixSessionEvents({sessionId:'reasonix:' + id, home:args.home, env:args.env, platform:'win32'});
    if (!reasonix.found) throw Error('Missing Reasonix session ' + id);
    results[id] = rows(groupEvents(reasonix.events));
  }
  console.log(JSON.stringify(results));
})().catch(error => { console.error(error); process.exitCode = 1; });
"""


def command_code(home, mark):
    workspace = home / '.commandcode/projects/fixture'
    stamp = instant(mark)
    user = {'type': 'message', 'id': 'command-user', 'timestamp': stamp,
            'message': {'role': 'user', 'content': [{'type': 'text', 'text': 'Outline the sample'}]}}
    reply = {'type': 'message', 'id': 'command-reply', 'parentId': user['id'], 'timestamp': stamp,
             'message': {'role': 'assistant', 'content': [{'type': 'text', 'text': 'Sample plan'}]},
             'usage': {'inputTokens': 30, 'outputTokens': 10, 'cacheReadTokens': 5,
                       'cacheWriteTokens': 2, 'costUsd': 0.025}, 'model': 'gpt-5.4'}
    write(workspace / 'current.jsonl', [
        {'type': 'session', 'version': 3, 'id': 'command-current', 'timestamp': stamp, 'cwd': 'C:/fixture/project'},
        user, reply,
    ], lines=True)


def dsh_entry(mark, sequence, kind, **data):
    return {'type': kind, 'seq': sequence, 'time': ticks(mark), 'data': data}


def dsh_prompt(mark, sequence):
    return dsh_entry(mark, sequence, 'user/message', source={'kind': 'user'}, content=[{'type': 'image'}])


def dsh_reply(mark, seq, prompt_tokens, output, cached, reasoning):
    return dsh_entry(mark, seq, 'assistant/message', turn=f'turn-{seq}', step=f'step-{seq}',
                     message={'id': f'dsh-reply-{seq}', 'source': {'provider': 'deepseek', 'model': 'deepseek-v4-pro'}},
                     usage={'inputTokens': prompt_tokens, 'outputTokens': output,
                            'cacheReadTokens': cached, 'cacheWriteTokens': 0, 'reasoningTokens': reasoning})


def frame(records):
    raw = '\n'.join(map(json.dumps, records)) + '\n'
    return zstandard.ZstdCompressor(write_checksum=True).compress(raw.encode('utf-8'))


def dsh(root, mark):
    session = root / 'fixture/dsh-current'
    header = {'type': 'session', 'id': 'dsh-current', 'cwd': 'C:/fixture/project',
              'createdAt': ticks(mark), 'isSeeded': True}
    kept = dsh_reply(mark, 4, 20, 10, 7, 4)
    write(session / 'session.jsonl', [
        {**header, 'isSeeded': False}, dsh_reply(mark, 20, 300, 50, 0, 0), kept,
    ], lines=True)
    archive = session / 'session.v4.jsonl.zstd'
    inherited = dsh_reply(mark, 1, 60, 30, 0, 0)
    boundary = dsh_entry(mark, 2, 'session/end-seed', inherited=True)
    attempt = dsh_entry(mark, 5, 'assistant/attempt', turn='turn-5', step='step-5',
                        message={'source': {'provider': 'deepseek', 'model': 'deepseek-v4-pro'}},
                        stream=[{'type': 'chunk', 'chunk': {'type': 'usage',
                                                          'usage': {'inputTokens': 4, 'outputTokens': 3}}}])
    archive.write_bytes(frame([header, inherited, boundary]) + frame([dsh_prompt(mark, 3), kept, kept, attempt]))
    return archive


def reasonix(root, mark):
    stats = root / 'stats' / f'{mark.date()}.jsonl'
    write(stats, [{'ts': ticks(mark), 'model': 'deepseek/deepseek-v4-pro', 'prompt': 100,
                   'cache_hit': 30, 'completion': 20, 'reasoning': 5, 'total': 120, 'requests': 1}],
          lines=True)
    project = root / 'projects/fixture/sessions'
    write(project / 'legacy-file.jsonl.meta',
          {'id': 'rx-events', 'model': 'deepseek-v4-pro', 'workspace_root': 'C:/fixture/project',
           'created_at': instant(mark), 'updated_at': instant(mark), 'custom_title': 'Reasonix typed sample'})
    write(project / 'legacy-file.jsonl.telemetry.json', {'usage': {
        'totalTokens': 120, 'promptTokens': 100, 'cacheHitTokens': 30,
        'completionTokens': 20, 'reasoningTokens': 5, 'sessionCostUsd': 0.02,
    }})
    write(project / 'legacy-file.events.jsonl', [
        {'type': 'user.message', 'ts': instant(mark), 'text': 'Explore the sample'},
        {'type': 'model.final', 'ts': instant(mark), 'turn': 1,
         'usage': {'prompt_tokens': 100, 'completion_tokens': 20, 'total_tokens': 120,
                   'reasoning_tokens': 5, 'cache_hit_tokens': 30}},
    ], lines=True)
    sessions = root / 'sessions'
    write(sessions / 'snapshot.meta.json', {'id': 'rx-snapshot', 'created_at': instant(mark),
                                           'custom_title': 'Reasonix saved snapshot'})
    write(sessions / 'snapshot.events.jsonl', [
        {'schema_version': 1, 'type': 'replace', 'messages': [
            {'id': 'rx-prompt', 'role': 'user', 'createdAt': instant(mark), 'raw_content': 'Snapshot prompt'},
        ]},
        {'schema_version': 1, 'type': 'append', 'message_index': 1, 'created_at': instant(mark), 'messages': [
            {'id': 'rx-reply', 'role': 'assistant', 'content': 'Saved reply'},
        ]},
    ], lines=True)


def devin(roaming, mark):
    session = roaming / 'devin/cli/sessions/devin-cli-fixture'
    write(session / 'meta.json', {'id': 'devin-cli-fixture', 'cwd': 'C:/fixture/project', 'model': 'claude-sonnet-4-6'})
    write(session / 'log.jsonl', [
        {'kind': 'node', 'at': mark.timestamp(), 'node': {'id': 2, 'message': {'role': 'assistant', 'metadata': {
            'request_id': 'devin-cli-reply', 'generation_model': 'claude-sonnet-4-6',
            'metrics': {'input_tokens': 30, 'output_tokens': 11, 'cache_read_tokens': 7, 'cache_creation_tokens': 2},
        }}}},
    ], lines=True)
    log = roaming / 'Devin/User/acp-events/devin-desktop-fixture.ndjson'
    write(log, [{'notification': {'sessionUpdate': 'usage_update', '_meta': {
        'cognition.ai/model': 'claude-sonnet-4-6', 'cognition.ai/inputTokens': 60,
        'cognition.ai/outputTokens': 8, 'cognition.ai/cachedReadTokens': 15,
    }}}], lines=True)
    # Desktop logs without an event timestamp fall back to file mtime.
    import os
    os.utime(log, (mark.timestamp(), mark.timestamp()))


def fx(home, mark):
    session = home / '.fx/sessions/fx-fixture'
    write(session / 'session.json', {'workspace_root': 'C:/fixture/project', 'updated_at_ms': ticks(mark)})
    write(session / 'usage-v2.json', {'schema_version': 1, 'session_id': 'fx-fixture', 'snapshot': {
        'schema_version': 2, 'request_count': 2, 'models': [
            {'model': 'zai/glm-5.2', 'total_cost': 0.01, 'input_tokens': 15, 'output_tokens': 8,
             'cache_read_tokens': 6, 'cache_write_tokens': 2, 'reasoning_tokens': 4, 'request_count': 1},
            {'model': 'local-model', 'total_cost': 0, 'input_tokens': 5, 'output_tokens': 2, 'request_count': 1},
        ],
    }})


def reference(scanner, ref, env, mark, root):
    date = str(mark.date())
    scan = subprocess.run([str(scanner), '--offline', '--json', '--no-spinner', '--client', CLIENTS,
                           '--group-by', 'client,model', '--since', date, '--until', date],
                          env=env, cwd=root, capture_output=True, check=True, timeout=35)
    aggregate = subprocess.run(['node', '-e', REFERENCE, str(ref)], input=scan.stdout,
                               capture_output=True, check=True, timeout=25)
    normalized = json.loads(aggregate.stdout)
    normalized.pop('kilo_cost')
    args = {'env': env, 'home': env['HOME'], 'dshRoot': str(Path(env['DSH_HOME']) / 'sessions')}
    details = subprocess.run(['node', '-e', DETAILS, str(ref)], input=json.dumps(args), cwd=root,
                             capture_output=True, timeout=35, text=True)
    if details.returncode:
        raise RuntimeError(details.stderr.strip())
    normalized['details'] = json.loads(details.stdout)
    normalized['scanner_rows'] = [
        {key: row[key] for key in ('client', 'model', 'cost', *FIELDS)}
        for row in json.loads(scan.stdout)['entries']
    ]
    return normalized


def turns(events, start, expected):
    deadline = time.perf_counter() + 45
    last = None
    while time.perf_counter() < deadline:
        try:
            event = events.events.get(timeout=max(0.001, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(event, Exception):
            raise event
        when, detail = event
        if when < start or detail.get('event') != 'turns':
            continue
        rows = []
        for row in detail['rows']:
            usage = {key: row[key] for key in FIELDS}
            rows.append({**usage, 'total': sum(usage[key] for key in FIELDS[:-1]),
                         'operation': row.get('operation'), 'unavailable': row.get('unavailable', False)})
        last = {'rows': rows, 'groups': detail['groups'], 'replies': detail['reply_counts']}
        if detail['complete'] and last == expected:
            return last
    raise TimeoutError(f'Turn details did not match. Last {last}, expected {expected}')


def replay(root, exe, scanner, ref):
    _, env = roots_and_settings(root)
    home, roaming = (Path(env[key]) for key in ('HOME', 'APPDATA'))
    env.update(DSH_HOME=str(root / 'DeepSeek workspace'), REASONIX_STATE_HOME='${FX_FIXTURE_STATE:-~/reasonix fixture}')
    mark = datetime.now().astimezone().replace(minute=15, second=0, microsecond=0)
    command_code(home, mark)
    archive = dsh(Path(env['DSH_HOME']) / 'sessions', mark)
    reasonix(home / 'reasonix fixture', mark)
    devin(roaming, mark)
    fx(home, mark)
    before = reference(scanner, ref, env, mark, root)
    assert set(before['raw_clients']) == set(CLIENTS.split(',')), before
    assert before['tools']['reasonix']['tokens'] == 120, before
    assert before['tools']['dsh']['tokens'] == 394, before

    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    cmd = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        events = RenderEvents(process)
        result = {'usage': compare_hub(port, secret, before['tools'], process), 'details': {}}
        model_period = periods(port, secret)['today']
        assert abs(model_period['clientCosts']['commandcode'] - 0.025) < 1e-9, model_period
        assert abs(model_period['clientCosts']['fx'] - 0.01) < 1e-9, model_period
        result['reported_costs'] = {tool: model_period['clientCosts'][tool] for tool in ('commandcode', 'fx')}
        for session in ('rx-events', 'rx-snapshot', 'dsh-current'):
            start = time.perf_counter()
            send_command(process, f'open-session {session}')
            result['details'][session] = turns(events, start, before['details'][session])

        expected = deepcopy(before['tools'])
        totals = expected['dsh']
        totals['tokens'] += 11
        totals['output'] += 3
        totals['cacheRead'] += 2
        totals['models']['deepseek-v4-pro'] += 11
        later = mark + timedelta(seconds=2)
        start = time.perf_counter()
        with archive.open('ab') as stream:
            stream.write(frame([dsh_prompt(later, 6), dsh_reply(later, 7, 6, 3, 2, 2)]))
        result['after_update'] = compare_hub(port, secret, expected, process)
        result['write_to_updated_hub_ms'] = round((time.perf_counter() - start) * 1000, 1)
        after = reference(scanner, ref, env, mark, root)
        assert after['tools'] == result['after_update']
        result['after_details'] = turns(events, start, after['details']['dsh-current'])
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
        assert hashlib.sha1(f'blob {len(content)}\0'.encode('ascii') + content).hexdigest() == expected, relative
    with tempfile.TemporaryDirectory(prefix='tm-cli-archives-') as directory:
        result = replay(Path(directory), exe, scanner, ref)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': scanner_hash, 'reference_commit': REFERENCE_HEAD,
                       'reference_blobs': FILES, 'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
