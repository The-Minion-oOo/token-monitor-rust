"""Check the headless agent with pinned Tokscale and generated local logs."""

import argparse
from contextlib import ExitStack, contextmanager
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
import secrets
import signal
import sqlite3
import subprocess
import sys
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


def write_app_prices(home):
    """A price list in the folder of the app, from a refresh some time ago."""
    if os.name == 'nt':
        folder = home / 'AppData/Local/TokenMonitorRust'
    elif sys.platform == 'darwin':
        folder = home / 'Library/Application Support/Token Monitor Rust'
    else:
        folder = home / '.local/state/token-monitor-rust'
    path = folder / 'tokscale/cache/pricing-litellm.json'
    path.parent.mkdir(parents=True)
    path.write_text(json.dumps({'timestamp': int(time.time()) - 40 * 86400, 'data': {
        'gpt-5.4': {'input_cost_per_token': 1e-3, 'output_cost_per_token': 1e-2},
    }}), encoding='utf-8')


def check_days(port, secret, at, today):
    """The days that the agent sent, with the prices of the app, and what it says about the computer."""
    history = request(port, '/api/history', secret)[1]
    rows = {row['date']: row for row in history['daily']}
    before = rows[f'{at - timedelta(days=1):%Y-%m-%d}']
    assert before['tokens'] == before['perClient']['codex']['tokens'] == 140
    assert abs(before['cost'] - .5) < 1e-9 and before['unpricedTokens'] == 0
    row = rows[f'{at:%Y-%m-%d}']
    assert row['tokens'] == today and abs(row['perClient']['codex']['cost'] - 1.5) < 1e-9
    assert history['coverage']['missingDevices'] == 0
    assert history['coverage']['through'] == f'{at:%Y-%m-%d}'
    device, = request(port, '/api/stats', secret)[1]['devices']
    assert device['agentRuntime'] == 'headless-agent' and device['agentVersion']
    assert device['osName'] and '-' in device['platform']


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
def daemon(argv, env, log, output=None):
    flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == 'nt' else 0
    with log.open('wb') as errors, subprocess.Popen(argv, env=env, creationflags=flags,
            stdout=output or errors, stderr=errors) as process:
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
    write_app_prices(home)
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
        with service(hub, root / 'hub', secret, port, expected_devices=1) as (host, _, _, _):
            assert wait_for(producer, lambda: check_tokens(3)) == device
            check_days(port, secret, at, 630 + (1650 if hermes else 0))
            other = argv.copy()
            other[other.index('--state-dir') + 1] = str(root / 'second-agent')
            second = subprocess.run([*other, '--once'], env=env, capture_output=True, timeout=30)
            assert second.returncode != 0 and b'already sends the usage' in second.stderr
            assert json.loads((state / 'identity.json').read_text())['id'] == device
    with service(hub, root / 'hub', secret, port, expected_devices=1):
        # Another state directory on this computer is still the same device.
        subprocess.run([*other, '--once'], env=env, check=True, timeout=30)
        assert check_tokens(3) == device
    check_saved_setup(home, agent, scanner, clients, env, port, lambda: check_tokens(3) == device)


def saved_setup(home):
    if os.name == 'nt':
        folder = home / 'AppData/Local/TokenMonitorRust'
    elif sys.platform == 'darwin':
        folder = home / 'Library/Application Support/Token Monitor Rust'
    else:
        folder = home / '.local/state/token-monitor-rust'
    return folder / 'agent' / 'agent.json'


def check_saved_setup(home, agent, scanner, clients, env, port, counted):
    def command(*words):
        return subprocess.run([str(agent), *words], env=env, capture_output=True, timeout=60,
                              stdin=subprocess.DEVNULL, text=True, encoding='utf-8')

    # Without a terminal nothing asks questions, and without a role nothing starts.
    for words in (['setup'], ['run'], ['status'], ['once']):
        refused = command(*words)
        assert refused.returncode != 0 and not refused.stdout, refused
    path = saved_setup(home)
    assert not path.exists()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps({
        'role': 'both', 'bind': f'{HOST}:{port}', 'name': 'Generated agent', 'clients': clients,
        'scanner': str(scanner), 'interval': 2, 'language': 'en',
    }), encoding='utf-8')
    preview = command('preview')
    assert json.loads(preview.stdout)['hostname'] == 'Generated agent'
    assert command('once').returncode != 0
    log = home / 'both.log'
    secret = env['TOKEN_MONITOR_RUST_HUB_SECRET']
    with daemon([str(agent), 'run'], env, log) as both:
        # One program is the Hub and the sender, and this computer is still one device.
        assert wait_for(both, counted)
        status = command('status')
        assert status.returncode == 0, status.stdout + status.stderr
        assert 'answers and accepts the secret' in status.stdout
        assert 'agent sends the usage of this computer to this Hub now' in status.stdout
        assert 'Codex 420 today' in status.stdout
        refused = command('run', 'agent')
        assert refused.returncode != 0
    assert secret not in status.stdout + status.stderr + preview.stdout + log.read_text()
    check_turns(home, agent, scanner, clients, env, port, counted)
    check_closed_pipe(home, agent, env, counted)
    if os.name != 'nt':
        check_terminal(agent, env)
    check_other_versions(path, command)


def check_turns(home, agent, scanner, clients, env, port, counted):
    argv = [str(agent), '--hub', f'http://{HOST}:{port}', '--scanner', str(scanner),
            '--state-dir', str(home / 'first-agent'), '--interval', '2', '--clients', clients]
    first, second = home / 'first.log', home / 'second.log'
    with ExitStack() as stack:
        sending = stack.enter_context(daemon(argv, env, first))
        # It has the right to send, although there is no Hub yet.
        wait_for(sending, lambda: b'Retrying.' in first.read_bytes())
        with daemon([str(agent), 'run'], env, second) as both:
            wait_for(both, lambda: b'waits until it stops' in second.read_bytes())
            # The Hub runs all the same and takes the usage of the first one.
            assert wait_for(both, counted)
            assert b'Shared' not in second.read_bytes()
            stack.close()
            wait_for(both, lambda: b'Shared' in second.read_bytes())
            assert counted()


def check_closed_pipe(home, agent, env, counted):
    log = home / 'closed.log'
    for words in (['status'], ['--help']):
        with log.open('wb') as errors, subprocess.Popen([str(agent), *words], env=env,
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors) as process:
            process.stdout.close()
            try:
                assert process.wait(timeout=30) == 0, words
            finally:
                if process.poll() is None:
                    process.kill()
        assert b'panicked' not in log.read_bytes()
    # A service goes on, because one that ends without a failure isn't started again.
    with daemon([str(agent), 'run'], env, log, subprocess.PIPE) as both:
        both.stdout.close()
        assert wait_for(both, counted)
        time.sleep(5)
        assert both.poll() is None and counted()
    assert b'panicked' not in log.read_bytes()


def check_terminal(agent, env):
    import select
    import termios

    env = dict(env, TERM='xterm-256color', CI='')
    for end in (signal.SIGTERM, signal.SIGHUP):
        master, terminal = os.openpty()
        try:
            termios.tcsetwinsize(terminal, (24, 80))
            before = termios.tcgetattr(terminal)
            shown = b''

            def read(until):
                nonlocal shown
                deadline = time.monotonic() + 20
                while until not in shown and time.monotonic() < deadline:
                    if select.select([master], [], [], .2)[0]:
                        shown += os.read(master, 65536)
                assert until in shown, (end, until)

            with subprocess.Popen([str(agent)], env=env, stdin=terminal, stdout=terminal,
                                  stderr=terminal) as process:
                try:
                    read(b'Token Monitor')
                    assert termios.tcgetattr(terminal) != before
                    process.send_signal(end)
                    read(b'\x1b[?1049l')
                    assert process.wait(timeout=8) == 0, end
                finally:
                    if process.poll() is None:
                        process.kill()
            assert termios.tcgetattr(terminal) == before, end
        finally:
            os.close(master)
            os.close(terminal)


def check_other_versions(path, command):
    saved = json.loads(path.read_text(encoding='utf-8'))
    path.write_text(json.dumps(dict(saved, language='generated')), encoding='utf-8')
    assert json.loads(command('preview').stdout)['hostname'] == 'Generated agent'
    for text in (json.dumps(dict(saved, role='generated')), '{'):
        path.write_text(text, encoding='utf-8')
        for words in (['run'], ['status'], ['once'], ['preview']):
            refused = command(*words)
            assert refused.returncode == 1 and not refused.stdout, refused
            assert 'token-monitor-agent setup' in refused.stderr, refused
        assert path.read_text(encoding='utf-8') == text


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
