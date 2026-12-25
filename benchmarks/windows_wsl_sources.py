"""Compare copied WSL databases with the pinned scanner on generated Linux homes.

No distribution is used. A generated folder stands in for its network path, and every
database keeps its rows in an open WAL while the app copies it.
"""

import argparse
from contextlib import closing
from datetime import datetime, timedelta
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import tempfile

import windows_agent_sessions as sessions
import windows_cli_archives as archives
import windows_database_sources as databases
import windows_desktop_sources as desktop
import windows_ide_sources as ide
import windows_regional_sources as regional
from windows_cli_sources import amp_thread

EARLIER = 'an_archive_of_the_earlier_scanner_counts_each_session_once'
TESTS = ('copied_homes_match_the_pinned_scanner', 'a_windows_session_counts_once_after_opencode_claims_it',
         'the_shared_days_are_the_history_with_prices_and_projects')
OPEN = []


def open_wal(path):
    """Hold a second connection so the rows stay in the WAL."""
    path.parent.mkdir(parents=True, exist_ok=True)
    keeper = sqlite3.connect(path)
    keeper.execute('PRAGMA journal_mode=WAL')
    keeper.execute('PRAGMA wal_autocheckpoint=0')
    keeper.execute('SELECT count(*) FROM sqlite_master').fetchone()
    OPEN.append(keeper)
    db = sqlite3.connect(path)
    db.execute('PRAGMA wal_autocheckpoint=0')
    return db


def copilot_databases(home, mark):
    write, instant = ide.write, ide.instant
    with closing(open_wal(home / '.copilot/data.db')) as db, db:
        db.execute('CREATE TABLE sessions (id TEXT, title TEXT, session_type TEXT, mode TEXT, model TEXT, '
                   'total_input_tokens INTEGER, total_output_tokens INTEGER, total_cached_tokens INTEGER, '
                   'total_reasoning_tokens INTEGER, total_nano_aiu INTEGER, created_at TEXT, agent TEXT, provider_id TEXT)')
        db.execute('INSERT INTO sessions VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
                   ('desktop', 'Sample', 'chat', 'agent', 'gpt-5.4', 100, 50, 25, 0, 0, instant(mark),
                    'github.copilot.default', 'github-copilot'))
    with closing(open_wal(home / '.copilot/session-store.db')) as db, db:
        db.executescript('''
            CREATE TABLE sessions (id TEXT PRIMARY KEY, cwd TEXT, repository TEXT, host_type TEXT, branch TEXT,
                summary TEXT, created_at TEXT, updated_at TEXT);
            CREATE TABLE assistant_usage_events (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT,
                turn_index INTEGER, model TEXT, copilot_usage_model TEXT, input_tokens INTEGER, output_tokens INTEGER,
                cache_read_tokens INTEGER, cache_write_tokens INTEGER, reasoning_tokens INTEGER,
                total_nano_aiu INTEGER, duration_ms INTEGER, created_at TEXT);
        ''')
        db.execute('INSERT INTO sessions (id, cwd, created_at) VALUES (?, ?, ?)', ('stored', '/work', instant(mark)))
        # The first row repeats a turn from the desktop database and must not count twice.
        for session, amount in (('desktop', 900), ('stored', 70)):
            db.execute('INSERT INTO assistant_usage_events (session_id, turn_index, model, input_tokens, output_tokens, '
                       'cache_read_tokens, cache_write_tokens, reasoning_tokens, total_nano_aiu, duration_ms, created_at) '
                       'VALUES (?, 0, ?, ?, 8, 20, 0, 0, 0, 500, ?)', (session, 'gpt-5.4', amount, instant(mark)))
    counts = {'model': 'gpt-5.4', 'inputTokens': 60, 'outputTokens': 6, 'cacheReadTokens': 10, 'cacheWriteTokens': 5,
              'reasoningTokens': 0, 'cost': 1.0, 'duration': 1500}
    write(home / '.copilot/session-state/cli-state/events.jsonl', [
        {'type': 'session.start', 'data': {'sessionId': 'cli-state', 'context': {'cwd': '/work'}},
         'id': 'start', 'timestamp': instant(mark)},
        {'type': 'session.usage_record', 'data': {'usage': counts}, 'id': 'record', 'timestamp': instant(mark)},
    ], lines=True)


def openclaw(home, mark):
    record = sessions.message(mark, 'claw-sqlite', 'assistant', counts=sessions.usage(13, 4))
    record['message']['timestamp'] = databases.ticks(mark)
    with closing(open_wal(home / '.openclaw/agents/main/agent/openclaw-agent.sqlite')) as db, db:
        db.execute('CREATE TABLE transcript_events (session_id TEXT, seq INTEGER, event_json TEXT, created_at INTEGER)')
        db.execute('INSERT INTO transcript_events VALUES (?, ?, ?, ?)',
                   ('claw-sqlite', 0, json.dumps(record), databases.ticks(mark)))
    legacy = sessions.message(mark, 'claw-legacy', 'assistant', counts=sessions.usage(10, 8, 3, 2))
    legacy['message']['timestamp'] = databases.ticks(mark)
    ide.write(home / '.clawdbot/agents/main/sessions/claw-legacy.jsonl',
              [sessions.start(mark, 'claw-legacy', '/work'), legacy], lines=True)


def claude_reply(mark, session, key, amount):
    return {'type': 'assistant', 'sessionId': session, 'timestamp': ide.instant(mark), 'requestId': 'request-' + key,
            'cwd': '/work', 'message': {'id': key, 'role': 'assistant', 'model': 'claude-sonnet-4-5',
                                        'usage': {'input_tokens': amount, 'output_tokens': 5}}}


def claude(home, mark):
    ide.write(home / '.claude/projects/work/plain.jsonl', [claude_reply(mark, 'plain', 'plain', 30)], lines=True)
    desktop_root = home / '.config/Claude/local-agent-mode-sessions/a/b/local_c/.claude/projects/work'
    ide.write(desktop_root / 'desktop.jsonl', [claude_reply(mark, 'desktop', 'desktop', 40)], lines=True)
    # OpenCode ran this session and counts it, so the Claude Code copy must be dropped.
    ide.write(home / '.claude/projects/work/claimed.jsonl', [claude_reply(mark, 'claimed', 'claimed', 5000)], lines=True)
    value = databases.reply(databases.ticks(mark), 17, 3, 0, 0, 0, 0.0) | {
        'model': {'id': 'claude-sonnet-4-5', 'providerID': 'claude-agent'},
        'content': [{'type': 'text', 'native': {'sessionID': 'claimed'}}]}
    with closing(open_wal(home / '.local/share/opencode/opencode-claims.db')) as db, db:
        db.execute('CREATE TABLE session_v2 (id TEXT PRIMARY KEY, title TEXT)')
        db.execute('CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, '
                   'seq INTEGER, time_created INTEGER, data TEXT)')
        stamp = databases.ticks(mark)
        db.execute('INSERT INTO session_message VALUES (?, ?, ?, ?, ?, ?)',
                   ('claimed-reply', 'opencode-claimed', 'assistant', 1, stamp, json.dumps(value)))
        db.execute('INSERT INTO session_v2 VALUES (?, ?)', ('opencode-claimed', 'Claimed session'))


def crc32c(data):
    value = 0xffffffff
    for byte in data:
        value ^= byte
        for _ in range(8):
            value = (value >> 1) ^ (0x82f63b78 if value & 1 else 0)
    return value ^ 0xffffffff


def sized(text):
    return ide.varint(len(text)) + text.encode('utf-16-be')


def v8(value):
    if isinstance(value, dict):
        fields = b''.join(v8(key) + v8(item) for key, item in value.items())
        return b'o' + fields + b'{' + ide.varint(len(value))
    if isinstance(value, list):
        size = ide.varint(len(value))
        return b'A' + size + b''.join(map(v8, value)) + b'$\0' + size
    if isinstance(value, str):
        return b'S' + ide.varint(len(value)) + value.encode()
    return b'N' + struct.pack('<d', value)


def level_log(payload):
    check = crc32c(b'\1' + payload)
    check = (((check >> 15) | (check << 17)) + 0xa282ead8) & 0xffffffff
    return struct.pack('<IHB', check, len(payload), 1) + payload


def claude_desktop_cache(home, mark):
    """Write one chat to the browser database Claude Desktop keeps."""
    folder = home / '.config/Claude/IndexedDB/https_claude.ai_0.indexeddb.leveldb'
    folder.mkdir(parents=True)
    (folder / 'LOCK').write_bytes(b'')
    (folder / 'CURRENT').write_bytes(b'MANIFEST-000001\n')
    (folder / 'MANIFEST-000001').write_bytes(level_log(b'\2\2'))
    chat = {'accountUuid': 'a', 'orgUuid': 'o', 'conversationUuid': 'chat', 'product': 'chat', 'tree': {
        'chat_messages': [{'sender': 'assistant', 'uuid': 'chat-message', 'model': 'claude-sonnet-4-5',
                           'created_at': ide.instant(mark), 'usage': {'input_tokens': 7, 'output_tokens': 3}}]}}
    rows = [(b'\0\0\0\0\xc9' + sized('https_claude.ai') + sized('claude-conversation-store'), b'\1'),
            (b'\0\1\0\0\x32\1\0', 'trees'.encode('utf-16-be')), (b'\0\1\0\0\x32\2\0', 'meta'.encode('utf-16-be')),
            (b'\0\1\1\1\1\1\0\1', b'\1\xff\x0f\xff\x0f' + v8(chat))]
    batch = struct.pack('<QI', 1, len(rows))
    for key, value in rows:
        batch += b'\1' + ide.varint(len(key)) + key + ide.varint(len(value)) + value
    (folder / '000002.log').write_bytes(level_log(batch))


def devin_database(home, mark):
    reply = {'role': 'assistant', 'metadata': {'request_id': 'devin-database-reply', 'generation_model': 'claude-sonnet-4-6',
             'metrics': {'input_tokens': 25, 'output_tokens': 4, 'cache_read_tokens': 6, 'cache_creation_tokens': 1}}}
    with closing(open_wal(home / '.local/share/devin/cli/sessions.db')) as db, db:
        db.execute('CREATE TABLE sessions (id TEXT, title TEXT, model TEXT, working_directory TEXT)')
        db.execute('CREATE TABLE message_nodes (row_id INTEGER PRIMARY KEY, session_id TEXT, chat_message TEXT, created_at INTEGER)')
        db.execute('INSERT INTO sessions VALUES (?, ?, ?, ?)', ('devin-database', 'Sample', 'claude-sonnet-4-6', '/work'))
        db.execute('INSERT INTO message_nodes VALUES (?, ?, ?, ?)',
                   (1, 'devin-database', json.dumps(reply), int(mark.timestamp())))


def hermes_profile(home, mark):
    databases.write_hermes(home / '.hermes/state.db', mark)
    databases.write_hermes(home / '.hermes/profiles/work/state.db', mark)
    with closing(open_wal(home / '.hermes/profiles/work/state.db')) as db, db:
        for table, column in (('sessions', 'id'), ('session_model_usage', 'session_id')):
            db.execute(f"UPDATE {table} SET {column} = 'hermes-profile', input_tokens = 70")


def newer_sources(home, mark):
    """Folders the scanner has read since 4.27.1."""
    instant, gemini = ide.instant, home / '.gemini'
    ide.write_antigravity_db(gemini / 'antigravity-insiders/conversations/c5d1a2e0-6b1c-4f4e-9f6a-0a5b8f1f2d11.db',
                             [('ag-insiders-turn', (210, 6000, 20, 100))])
    # This conversation has no database.
    ide.write(gemini / 'antigravity-cli/brain/transcript-only/.system_generated/logs/transcript.jsonl', [
        {'step_index': 2, 'type': 'PLANNER_RESPONSE', 'status': 'DONE', 'created_at': instant(mark), 'model': 'gemini-4-neon',
         'input_tokens': 1, 'cache_read_tokens': 200, 'output_tokens': 300, 'thinking_output_tokens': 120}], lines=True)
    counts = {'inputTokens': 67761, 'outputTokens': 407, 'cachedReadTokens': 66560, 'cacheCreationTokens': 0,
              'reasoningTokens': 272, 'totalTokens': 68168, 'modelCalls': 1}
    session = counts | {'modelUsage': {'grok-4.7': counts}, 'turnCount': 1, 'primaryModelId': 'grok-4.7'}
    ide.write(home / '.grok/agent-host/sessions/hosted/usage.json', {
        'sessionId': 'hosted', 'updatedAt': instant(mark), 'session': session,
        'turns': [session | {'turnNumber': 1, 'endedAt': instant(mark), 'turnId': 'turn'}]})
    call = {'schema_version': 2, 'ts': instant(mark), 'model': 'claude-sonnet-4-5', 'session_key': 'cli:one',
            'root_session_key': 'cli:one', 'finish_reason': 'stop', 'input_tokens': 100, 'output_tokens': 50,
            'cache_read_tokens': 20, 'cache_write_tokens': 5, 'reasoning_tokens': 30, 'cost_usd': 0.01}
    # Raven logs the call of a subagent a second time.
    ide.write(home / f'.raven/telemetry/usage-{mark:%Y-%m-%d}.jsonl',
              [call, call | {'session_key': 'cli:one:subagent:t', 'finish_reason': None}], lines=True)
    ide.write(home / '.augment/sessions/one.json', {
        'sessionId': 'one', 'agentState': {'modelId': 'claude-sonnet-4-5'}, 'chatHistory': [{
            'completed': True, 'finishedAt': instant(mark), 'sequenceId': 1, 'exchange': {
                'model_id': 'claude-sonnet-4-5', 'request_id': 'reply', 'response_nodes': [{'type': 10, 'token_usage': {
                    'input_tokens': 1000, 'output_tokens': 50, 'cache_read_input_tokens': 200,
                    'cache_creation_input_tokens': 7}}]}}]})


def linux_home(home, today):
    prior = today - timedelta(days=1)
    data, code = home / '.local/share', home / '.config/Code/User'
    ide.copilot(home, code, today)
    copilot_databases(home, today)
    ide.cline(home, code, today, prior)
    ide.kilo(data, code, today)
    ide.zed(data, today)
    ide.kiro(home, home / '.config', today)
    ide.antigravity(home, home / 'unused', today)
    databases.write_opencode(data / 'opencode/opencode.db', today, prior)
    hermes_profile(home, today)
    with closing(open_wal(data / 'goose/sessions/sessions.db')) as db:
        databases.write_goose(db, today, prior)
    desktop.mimo(data / 'mimocode/mimocode.db', today)
    desktop.unsloth(home / '.unsloth/studio/studio.db', today)
    regional.buddy_logs(home, today, prior)
    regional.zcode(home, today)
    archives.devin(home / '.config', today)
    # The Linux command-line tool keeps its sessions apart from the desktop app.
    (data / 'devin').mkdir(parents=True, exist_ok=True)
    (home / '.config/devin/cli').rename(data / 'devin/cli')
    devin_database(home, today)
    openclaw(home, today)
    claude(home, today)
    claude_desktop_cache(home, today)
    newer_sources(home, today)
    ide.write(home / '.config/tokscale/amp-cache/threads/T-both.json', amp_thread('T-both', today, 500))
    ide.write(data / 'amp/threads/T-both.json', amp_thread('T-both', today, 7))
    ide.write(data / 'amp/threads/T-local.json', amp_thread('T-local', today, 60))
    old = (today - timedelta(hours=1)).timestamp()
    os.utime(data / 'amp/threads/T-both.json', (old, old))


def build_test():
    command = ['cargo', 'test', '--locked', '-j', '5', '--lib', '--no-run', '--message-format=json']
    built = subprocess.run(command, cwd=Path(__file__).parents[1], stdout=subprocess.PIPE, check=True)
    messages = map(json.loads, built.stdout.splitlines())
    return next(message['executable'] for message in messages if message.get('executable'))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--earlier-scanner', type=Path, help='Tokscale 4.24.0, to check an archive it wrote')
    args = parser.parse_args()
    scanner = args.scanner.resolve()
    if hashlib.sha256(scanner.read_bytes()).hexdigest() != databases.SCANNER_SHA256:
        raise SystemExit('Use the pinned Tokscale 4.27.1 scanner.')
    tests = TESTS if args.earlier_scanner is None else (*TESTS, EARLIER)
    test = build_test()
    for module in (databases, desktop, ide, regional):
        module.open_db = open_wal
    today = datetime.now().astimezone().replace(minute=0, second=0, microsecond=0)
    with tempfile.TemporaryDirectory(prefix='tm-wsl-', ignore_cleanup_errors=True) as folder:
        mount = Path(folder) / 'Fixture'
        linux_home(mount / 'home/sample', today)
        assert any(path.stat().st_size for path in mount.rglob('*-wal'))
        # The scanner also looks in app-data folders and tool variables. Start from an empty
        # environment so it can only find the generated files.
        failed = False
        for test_name in tests:
            # A short name keeps the paths below it within SQLite's limit.
            empty = Path(folder) / str(tests.index(test_name))
            empty.mkdir()
            env = {name: str(empty) for name in (
                'USERPROFILE', 'HOME', 'APPDATA', 'LOCALAPPDATA', 'PROGRAMDATA', 'TEMP', 'TMP', 'TOKSCALE_CONFIG_DIR',
                'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME', 'XDG_STATE_HOME')}
            env |= {name: os.environ[name] for name in ('SystemRoot', 'ComSpec')}
            env |= {'TOKEN_MONITOR_TEST_SCANNER': str(scanner), 'TOKEN_MONITOR_TEST_WSL_MOUNT': str(mount)}
            if test_name == EARLIER:
                env['TOKEN_MONITOR_TEST_EARLIER_SCANNER'] = str(args.earlier_scanner.resolve())
            command = [test, f'usage::wsl::tests::{test_name}', '--exact', '--ignored', '--nocapture']
            failed |= subprocess.run(command, cwd=empty, env=env).returncode != 0
        for db in OPEN:
            db.close()
    raise SystemExit(failed)


if __name__ == '__main__':
    main()
