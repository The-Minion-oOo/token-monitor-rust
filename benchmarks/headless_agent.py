"""Check the headless agent with pinned Tokscale and generated local logs."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
import secrets
import signal
import sqlite3
import subprocess
import tempfile
import time
import uuid

from standalone_hub import HOST, available_port, event, request, service, stop, stream


CANARY = 'Generated private transcript canary'


def write_codex(home, stamp, turns, identity=None):
    if identity is None:
        identity = str(uuid.uuid4())
    path = home / '.codex' / 'sessions' / stamp.strftime('%Y/%m/%d') / f'rollout-{stamp:%Y-%m-%dT%H-%M-%S}-{identity}.jsonl'
    path.parent.mkdir(parents=True, exist_ok=True)
    def tokens(n):
        return {'input_tokens': 100 * n, 'output_tokens': 40 * n, 'total_tokens': 140 * n}
    at = stamp.isoformat(timespec='milliseconds')
    records = [
        {'timestamp': at, 'type': 'session_meta', 'payload': {'id': identity, 'cwd': str(home)}},
        {'timestamp': at, 'type': 'turn_context', 'payload': {'model': 'gpt-5.4'}},
        {'timestamp': at, 'type': 'response_item', 'payload': {
            'type': 'message', 'role': 'user', 'content': [{'type': 'input_text', 'text': CANARY}],
        }},
        {'timestamp': at, 'type': 'event_msg', 'payload': {'type': 'token_count', 'info': {
            'last_token_usage': tokens(turns), 'total_token_usage': tokens(turns),
        }}},
    ]
    path.write_text(''.join(json.dumps(record) + '\n' for record in records), encoding='utf-8')
    return identity


def write_claude(home, stamp):
    identity = str(uuid.uuid4())
    path = home / '.claude' / 'projects' / 'generated' / f'{identity}.jsonl'
    path.parent.mkdir(parents=True)
    record = {'timestamp': stamp.isoformat(), 'type': 'assistant', 'sessionId': identity,
              'uuid': str(uuid.uuid4()), 'message': {'id': 'generated-reply', 'role': 'assistant',
              'model': 'claude-sonnet-4-6', 'content': [{'type': 'text', 'text': CANARY}],
              'usage': {'input_tokens': 150, 'output_tokens': 60}}}
    path.write_text(json.dumps(record) + '\n', encoding='utf-8')


def write_hermes(home, stamp):
    path = home / '.hermes' / 'state.db'
    path.parent.mkdir(parents=True)
    with sqlite3.connect(path) as db:
        db.executescript('''
            CREATE TABLE sessions (id TEXT PRIMARY KEY, model TEXT, billing_provider TEXT, started_at REAL,
                message_count INTEGER, input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER,
                cache_write_tokens INTEGER, reasoning_tokens INTEGER, actual_cost_usd REAL, estimated_cost_usd REAL);
            CREATE TABLE session_model_usage (session_id TEXT, model TEXT, billing_provider TEXT, input_tokens INTEGER,
                output_tokens INTEGER, cache_read_tokens INTEGER, cache_write_tokens INTEGER, reasoning_tokens INTEGER,
                actual_cost_usd REAL, estimated_cost_usd REAL);
        ''')
        row = ('generated-hermes', 'claude-sonnet-4-5', 'anthropic')
        amounts = (1000, 400, 200, 50, 150, 1.25, 1.25)
        db.execute('INSERT INTO sessions VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
                   (*row, stamp.timestamp(), 2, *amounts))
        db.execute('INSERT INTO session_model_usage VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)', (*row, *amounts))
    db.close()


def wait_for(process, read):
    deadline = time.monotonic() + 35
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise AssertionError('The agent exited before the expected usage was visible')
        if result := read():
            return result
        time.sleep(.08)
    raise TimeoutError('The expected agent usage did not arrive')


@contextmanager
def daemon(argv, env, log):
    flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == 'nt' else 0
    with log.open('wb') as output, subprocess.Popen(argv, env=env, creationflags=flags,
            stdout=output, stderr=output) as process:
        try:
            yield process
        except BaseException:
            if process.poll() is None:
                process.kill()
            raise
        else:
            process.send_signal(signal.CTRL_BREAK_EVENT if os.name == 'nt' else signal.SIGTERM)
            try:
                assert process.wait(timeout=8) == 0
            finally:
                if process.poll() is None:
                    process.kill()


def check(root, agent, hub, scanner, hermes):
    home = root / 'home'
    at = datetime.now().astimezone()
    identity = write_codex(home, at, 1)
    write_codex(home, at - timedelta(days=1), 1)
    write_claude(home, at)
    if hermes:
        write_hermes(home, at)
    secret = secrets.token_urlsafe(24)
    state = root / 'agent'
    env = dict(os.environ, HOME=str(home), USERPROFILE=str(home),
               CODEX_HOME=str(home / '.codex'), CLAUDE_CONFIG_DIR=str(home / '.claude'),
               HERMES_HOME=str(home / '.hermes'), XDG_DATA_HOME=str(home / '.local/share'),
               XDG_CONFIG_HOME=str(home / '.config'), XDG_STATE_HOME=str(home / '.local/state'),
               LOCALAPPDATA=str(home / 'AppData/Local'), TOKEN_MONITOR_RUST_HUB_SECRET=secret)
    port = available_port()
    clients = 'codex,claude,hermes' if hermes else 'codex,claude'
    argv = [str(agent), '--hub', f'http://{HOST}:{port}', '--scanner', str(scanner),
            '--state-dir', str(state), '--interval', '2', '--clients', clients]
    log = root / 'agent.log'

    def check_tokens(turns):
        try:
            stats = request(port, '/api/stats', secret)[1]
        except ConnectionError:
            return None
        expected = 140 * turns + 210 + (1650 if hermes else 0)
        periods = stats.get('periods', {})
        if periods.get('today', {}).get('totalTokens') != expected:
            return None
        assert periods['month']['totalTokens'] == expected + (140 if at.day > 1 else 0)
        assert periods['allTime']['totalTokens'] == expected + 140
        assert periods['today']['clients']['codex'] == 140 * turns
        assert periods['today']['clients']['claude'] == 210
        if hermes:
            assert periods['today']['clients']['hermes'] == 1650
        contents = json.dumps(stats)
        assert all(private not in contents for private in (CANARY, str(home), secret, identity))
        assert len(stats['devices']) == 1
        return stats['devices'][0]['deviceId']

    dry = subprocess.run([*argv, '--dry-run'], env=env, capture_output=True, timeout=30)
    assert dry.returncode == 0, dry.stderr.decode(errors='replace')
    assert json.loads(dry.stdout)['periods']['today']['totalTokens'] == 350 + (1650 if hermes else 0)
    assert not state.exists()
    with daemon(argv, env, log) as producer:
        wait_for(producer, lambda: b'Retrying.' in log.read_bytes())
        write_codex(home, at, 2, identity)
        with service(hub, root / 'hub', secret, port) as (host, _, _, _):
            device = wait_for(producer, lambda: check_tokens(2))
            with stream(port, secret) as live:
                event(live)
                stop(host, live)
        write_codex(home, at, 3, identity)
        with service(hub, root / 'hub', secret, port) as (host, _, _, _):
            assert wait_for(producer, lambda: check_tokens(3)) == device
            other = argv.copy()
            other[other.index('--state-dir') + 1] = str(root / 'second-agent')
            second = subprocess.run([*other, '--once'], env=env, capture_output=True, timeout=30)
            assert second.returncode != 0 and b'already sends the usage' in second.stderr
            assert json.loads((state / 'identity.json').read_text())['id'] == device
    with service(hub, root / 'hub', secret, port):
        # Another state directory on this computer is still the same device.
        subprocess.run([*other, '--once'], env=env, check=True, timeout=30)
        assert check_tokens(3) == device


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('agent', 'hub', 'scanner'):
        parser.add_argument(f'--{name}', required=True, type=Path)
    parser.add_argument('--hermes', action='store_true')
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-agent-') as directory:
        check(Path(directory), args.agent.resolve(strict=True), args.hub.resolve(strict=True),
              args.scanner.resolve(strict=True), args.hermes)
    print('Headless agent scan, offline recovery, and restart passed.')


if __name__ == '__main__':
    main()
