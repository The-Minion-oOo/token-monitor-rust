"""Replay database-backed usage and session details in an isolated Windows profile."""

import argparse
from contextlib import ExitStack, closing
from datetime import datetime, timedelta
import hashlib
import json
from pathlib import Path
import platform
from queue import Empty
import secrets
import sqlite3
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, repeat_until, roots_and_settings, send_command
from windows_model_pricing import fetch, periods


SCANNER_SHA256 = '050ef2bd36af86adc7c135c909bbde3b3a0a1026a43ed3c0acabaf23b2c78b37'
REFERENCE_HEAD = 'ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4'
REFERENCE_FILES = {
    'src/shared/history.js': '331e2847011436c5f4c0b4e1e86eae3b9319db27',
    'src/shared/providers/opencode/session.js': 'c657554d65ccd9d3cdcc1cea8a3265ec3dc484b8',
}
TOOLS = ('opencode', 'hermes', 'goose')
SESSIONS = ('current-database-session', 'other-database-session', 'legacy-database-session')
REFERENCE_SCRIPT = """
const fs = require('node:fs');
const path = require('node:path');
const {sumTokens, sumOutputTokens} = require(path.join(process.argv[1], 'src/shared/history.js'));
const {readSessionEvents} = require(path.join(process.argv[1], 'src/shared/providers/opencode/session.js'));
const {db, ids, reports} = JSON.parse(fs.readFileSync(0, 'utf8'));
const usage = reports.map(rows => {
  const totals = {};
  for (const row of rows) {
    const entry = totals[row.client] ||= {total: 0, output: 0, cache: 0};
    entry.total += sumTokens(row, row.client);
    entry.output += sumOutputTokens(row, row.client);
    entry.cache += row.cacheRead;
  }
  return totals;
});
const details = ids.map(id => {
  const details = readSessionEvents(id, {dbPaths: [db]});
  if (!details.found) throw Error(`Reference could not read ${id}`);
  return details.events.filter(event => event.kind === 'turn' && event.tokens.total > 0)
    .map(({tokens}) => tokens);
});
console.log(JSON.stringify({usage, details}));
"""


def open_db(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    return sqlite3.connect(path)


def ticks(mark):
    return int(mark.timestamp() * 1000)


def reply(mark, input_tokens, output, reasoning, read, write, cost, **extra):
    return dict(role='assistant', modelID='gpt-5.4', providerID='openai',
                time={'created': mark, 'completed': mark + 100}, cost=cost,
                tokens={'input': input_tokens, 'output': output, 'reasoning': reasoning,
                        'cache': {'read': read, 'write': write}}, **extra)


def write_opencode(path, mark, prior):
    current, other, legacy = SESSIONS
    with closing(open_db(path)) as db, db:
        db.executescript('''
            CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);
            CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
            CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
            CREATE TABLE session_v2 (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);
            CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT);
        ''')
        for session, title, date in ((current, 'Shared database first prompt', mark),
                                     (other, 'Shared database second prompt', mark),
                                     (legacy, 'Legacy database prompt', prior)):
            stamp = ticks(date)
            row = (session, title, 'C:/fixture/workspace', stamp, stamp + 500)
            if session != legacy:
                db.execute('INSERT INTO session_v2 VALUES (?, ?, ?, ?, ?)', row)
                command = 'INSERT INTO session_message VALUES (?, ?, ?, ?, ?, ?)'
                db.execute(command, (session + '-user', session, 'user', 1, stamp,
                                     json.dumps({'text': title, 'time': {'created': stamp}})))
                answer = (reply(stamp + 100, 90, 40, 12, 11, 9, 0.07) if session == current
                          else reply(stamp + 100, 20, 15, 6, 2, 1, 0.02))
                db.execute(command, (session + '-reply', session, 'assistant', 2, stamp + 100, json.dumps(answer)))
                if session == current:
                    db.execute(command, ('compact', session, 'compaction', 3, stamp + 200,
                                         json.dumps({'time': {'created': stamp + 200}})))
                    db.execute('INSERT INTO message VALUES (?, ?, ?, ?)',
                               (session + '-reply', session, stamp + 100, json.dumps(answer)))
                    db.execute('INSERT INTO message VALUES (?, ?, ?, ?)', ('old-summary', session, stamp + 250,
                               json.dumps(reply(stamp + 250, 15, 7, 2, 0, 0, 0.03, summary=True, parentID='compact'))))
            if session != other:
                db.execute('INSERT INTO session VALUES (?, ?, ?, ?, ?)', row)
        stamp = ticks(prior)
        db.execute('INSERT INTO message VALUES (?, ?, ?, ?)',
                   ('legacy-user', legacy, stamp, json.dumps({'role': 'user', 'time': {'created': stamp}})))
        db.execute('INSERT INTO part VALUES (?, ?, ?, ?, ?)',
                   ('legacy-text', 'legacy-user', legacy, stamp, json.dumps({'type': 'text', 'text': 'Legacy question'})))
        db.execute('INSERT INTO message VALUES (?, ?, ?, ?)',
                   ('legacy-answer', legacy, stamp + 100, json.dumps(reply(stamp + 100, 101, 29, 9, 10, 2, 0.04))))
    # A channel database with metadata alone must not hide turns in the main database.
    with closing(open_db(path.with_name('opencode-beta.db'))) as db, db:
        db.execute('CREATE TABLE session_v2 (id TEXT PRIMARY KEY, title TEXT)')
        db.execute('INSERT INTO session_v2 VALUES (?, ?)', (current, 'Shared database first prompt'))


def write_hermes(path, mark):
    with closing(open_db(path)) as db, db:
        db.executescript('''
            CREATE TABLE sessions (id TEXT PRIMARY KEY, model TEXT, billing_provider TEXT, started_at REAL,
                message_count INTEGER, input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER,
                cache_write_tokens INTEGER, reasoning_tokens INTEGER, actual_cost_usd REAL, estimated_cost_usd REAL);
            CREATE TABLE session_model_usage (session_id TEXT, model TEXT, billing_provider TEXT, input_tokens INTEGER,
                output_tokens INTEGER, cache_read_tokens INTEGER, cache_write_tokens INTEGER, reasoning_tokens INTEGER,
                actual_cost_usd REAL, estimated_cost_usd REAL);
        ''')
        owner = ('hermes-fixture', 'claude-sonnet-4-5', 'anthropic')
        amounts = (1000, 400, 200, 50, 150, 1.25, 1.25)
        db.execute('INSERT INTO sessions VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
                   (*owner, mark.timestamp(), 2, *amounts))
        db.execute('INSERT INTO session_model_usage VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)', (*owner, *amounts))


def write_goose(db, mark, prior):
    db.executescript('''
        PRAGMA journal_mode=WAL;
        PRAGMA wal_autocheckpoint=0;
        CREATE TABLE sessions (id TEXT PRIMARY KEY, model_config_json TEXT, provider_name TEXT,
            created_at TEXT, total_tokens INTEGER, input_tokens INTEGER, output_tokens INTEGER,
            accumulated_total_tokens INTEGER, accumulated_input_tokens INTEGER, accumulated_output_tokens INTEGER);
    ''')
    model = json.dumps({'model_name': 'claude-sonnet-4-20250514'})
    for name, date, input_tokens, output, total in (('goose-today', mark, 1200, 340, 1600),
                                                    ('goose-prior', prior, 80, 20, 100)):
        db.execute('INSERT INTO sessions VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
                   (name, model, 'anthropic', date.isoformat(), 1, 1, 0, total, input_tokens, output))
    db.commit()


def reference(reference_root, scanner, env, dates, database):
    reports = []
    for day in dates:
        args = [str(scanner), '--offline', '--json', '--no-spinner', '--group-by', 'client,session,model',
                '--client', ','.join(TOOLS), '--since', str(day), '--until', str(day)]
        run = subprocess.run(args, check=True, env=env, capture_output=True, timeout=30)
        reports.append(json.loads(run.stdout)['entries'])
    run = subprocess.run(['node', '-e', REFERENCE_SCRIPT, str(reference_root)], check=True,
                         input=json.dumps({'db': str(database), 'ids': SESSIONS, 'reports': reports}),
                         capture_output=True, encoding='utf-8', timeout=20)
    return json.loads(run.stdout)


def compare_today(port, secret, expected, process):
    def ready():
        found = periods(port, secret).get('today', {})
        clients = found.get('clients', {})
        if any(clients.get(tool, 0) != row['total'] for tool, row in expected.items()):
            return None
        total = sum(row['total'] for row in expected.values())
        if found.get('totalTokens') != total:
            return None
        result = {tool: {'total': clients[tool], 'output': found['clientOutputs'].get(tool, 0),
                         'cache': found['clientCacheReads'].get(tool, 0)} for tool in expected}
        assert expected == result, (expected, result)
        return result

    return repeat_until(ready, f'Hub Today usage {expected}', process, timeout=35)


def wait_turns(events, expected, normalized):
    deadline = time.perf_counter() + 15
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0.01, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        _, event = item
        if event.get('event') != 'turns':
            continue
        observed = [{**{key: row[key] for key in ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')},
                     'total': sum(row[key] for key in ('input', 'output', 'cacheRead', 'cacheWrite'))}
                    for row in event['rows']]
        assert event['complete'] and observed == expected, (event, expected)
        normalized_total = sum(raw['total'] + (raw['reasoning'] if row.get('reasoningSeparate') else 0)
                               for raw, row in zip(observed, event['rows']))
        assert normalized_total == normalized, (normalized_total, normalized)
        return {'rows': observed, 'groups': event['groups'], 'normalized_total': normalized_total}
    raise TimeoutError('OpenCode turns did not arrive')


def replay(root, exe, scanner, ref, stack):
    _, env = roots_and_settings(root)
    env.update({key: str(root / name) for key, name in
                (('XDG_DATA_HOME', 'xdg'), ('HERMES_HOME', 'hermes'), ('GOOSE_PATH_ROOT', 'goose'))})
    now = datetime.now().astimezone()
    mark = now.replace(minute=0, second=0, microsecond=0)
    prior = mark - timedelta(days=1)
    opencode = root / 'xdg/opencode/opencode.db'
    write_opencode(opencode, mark, prior)
    write_hermes(root / 'hermes/state.db', mark)
    goose = stack.enter_context(closing(open_db(root / 'goose/data/sessions/sessions.db')))
    write_goose(goose, mark, prior)
    before = reference(ref, scanner, env, [now.date(), prior.date()], opencode)
    assert {tool: row['total'] for tool, row in before['usage'][0].items()} == {'opencode': 230, 'hermes': 1650, 'goose': 1540}, before
    assert {tool: row['total'] for tool, row in before['usage'][1].items()} == {'opencode': 151, 'goose': 100}, before
    assert [len(rows) for rows in before['details']] == [2, 1, 1], before
    port = port_for_run()
    secret = secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    args = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        events = RenderEvents(process)
        rust = {'today': compare_today(port, secret, before['usage'][0], process)}
        rust['render_ms'] = round((events.wait(start, render={'tokens': 3420})['render'] - start) * 1000, 1)

        def read_prior():
            payload = fetch(port, secret, '/api/history')
            for day in payload.get('daily', []):
                if day['date'] == str(prior.date()) and day['tokens'] == 251:
                    return {tool: day['perClient'][tool]['tokens'] for tool in before['usage'][1]}
            return None

        rust['prior_day'] = repeat_until(read_prior, 'prior-day database usage', process, timeout=35)
        assert rust['prior_day'] == {tool: row['total'] for tool, row in before['usage'][1].items()}
        send_command(process, 'sessions')
        send_command(process, 'search Shared database')
        events.wait(0, sessions={'matches': 2})
        rust['details'] = {}
        for session_id, expected, total in zip(SESSIONS, before['details'], [186, 44, 151]):
            send_command(process, f'open-session {session_id}')
            rust['details'][session_id] = wait_turns(events, expected, total)
        written = time.perf_counter()
        goose.execute('UPDATE sessions SET accumulated_total_tokens=1700, accumulated_input_tokens=1260, '
                      'accumulated_output_tokens=380 WHERE id=?', ('goose-today',))
        goose.commit()
        updated = {**before['usage'][0], 'goose': {'total': 1640, 'output': 380, 'cache': 0}}
        rust['after_wal_update'] = compare_today(port, secret, updated, process)
        rust['wal_update_ms'] = round((time.perf_counter() - written) * 1000, 1)
        after = reference(ref, scanner, env, [now.date()], opencode)
        assert rust['after_wal_update'] == after['usage'][0], after
        send_command(process, f'open-session {SESSIONS[0]}')
        wait_turns(events, before['details'][0], 186)
        with closing(open_db(opencode)) as connection:
            connection.executescript('PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;')
            stamp = ticks(mark) + 400
            connection.execute('INSERT INTO session_message VALUES (?, ?, ?, ?, ?, ?)',
                               ('incremental-answer', SESSIONS[0], 'assistant', 4, stamp,
                                json.dumps(reply(stamp, 26, 7, 0, 1, 2, 0.01))))
            connection.commit()
            after_opencode = reference(ref, scanner, env, [now.date()], opencode)
            assert after_opencode['usage'][0]['opencode']['total'] == 266, after_opencode
            rust['after_opencode_wal_update'] = compare_today(port, secret, after_opencode['usage'][0], process)
            rust['updated_open_turns'] = wait_turns(events, after_opencode['details'][0], 222)
        return {'rust': rust, 'reference': before, 'reference_after_wal_update': after['usage'][0],
                'reference_after_opencode_wal_update': after_opencode}

    start = time.perf_counter()
    return run_app(root, env, args, collect, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', default=Path('target/release/token-monitor-rust.exe'), type=Path)
    parser.add_argument('--scanner', required=True, type=Path)
    parser.add_argument('--reference', required=True, type=Path, help='archive from the pinned reference commit')
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    scanner = args.scanner.resolve(strict=True)
    exe = args.exe.resolve(strict=True)
    ref = args.reference.resolve(strict=True)
    assert hashlib.sha256(scanner.read_bytes()).hexdigest() == SCANNER_SHA256, 'Unexpected Tokscale build'
    for path, expected in REFERENCE_FILES.items():
        data = (ref / path).read_bytes()
        git_blob = hashlib.sha1(f'blob {len(data)}\0'.encode('ascii') + data).hexdigest()
        assert git_blob == expected, f'Unexpected reference file: {path}'
    with ExitStack() as stack:
        temp = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix='tm-database-replay-')))
        result = replay(temp, exe, scanner, ref, stack)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': SCANNER_SHA256, 'reference_commit': REFERENCE_HEAD,
                       'reference_git_blobs': REFERENCE_FILES,
                       'windows': platform.version(), 'samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
