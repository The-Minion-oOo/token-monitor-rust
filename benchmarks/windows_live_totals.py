"""Check cost and wider totals on a second Hub while generated turns are being written.

The run compares the totals that followed Today with a new profile's full scan of the same logs.
"""

import argparse
import hashlib
import json
import secrets
import subprocess
import tempfile
import time
from datetime import datetime
from pathlib import Path

import windows_baseline as wb
from windows_desktop_hub_client import command, request
from windows_saved_hubs import saved

FIELDS = ('totalTokens', 'outputTokens', 'costUsd', 'unpricedTokens', 'clientCosts',
          'models', 'modelCosts', 'modelUnpricedTokens')
CLAUDE_TURN_USD = 0.00135
START_TOKENS, START_TURNS, STEP_TOKENS = 28_000, 80, 350


def periods(port, secret):
    data = request(port, '/api/stats', secret).get('periods', {})
    return {name: {field: (data.get(name) or {}).get(field) for field in FIELDS}
            for name in ('today', 'month', 'allTime')}


def same(left, right):
    if isinstance(left, dict) and isinstance(right, dict):
        return left.keys() == right.keys() and all(same(left[key], right[key]) for key in left)
    if isinstance(left, float) or isinstance(right, float):
        return None not in (left, right) and abs(left - right) < 1e-9
    return left == right


def full_scan(exe, scanner, root, env):
    """Reads the same logs from a profile that has never seen them."""
    port, secret = wb.port_for_run(), secrets.token_urlsafe(24)
    fresh = root / 'fresh'
    fresh.mkdir()
    app = subprocess.Popen(
        command(exe, scanner, port), cwd=root, stdin=subprocess.PIPE,
        env={**env, 'LOCALAPPDATA': str(fresh), 'TOKEN_MONITOR_RUST_HUB_SECRET': secret},
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        wait_until(lambda: all(row['costUsd'] for row in periods(port, secret).values()), 60,
                   'The comparison scan did not finish')
        return periods(port, secret)
    finally:
        quit_app(app)


def quit_app(app):
    try:
        wb.send_command(app, 'quit')
        app.wait(12)
    except (OSError, subprocess.TimeoutExpired):
        app.kill()
        app.wait()


def wait_until(check, seconds, message):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            if check():
                return
        except OSError:
            pass
        time.sleep(0.2)
    raise TimeoutError(message)


def run(exe, hub, scanner, seconds):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        root = Path(folder)
        codex, claude, session, _ = wb.write_fixture(root, 'large')
        _, env = wb.roots_and_settings(root)
        remote, own = wb.port_for_run(), wb.port_for_run()
        remote_secret, own_secret = secrets.token_urlsafe(24), secrets.token_urlsafe(24)
        server = subprocess.Popen(
            [str(hub), '--bind', f'127.0.0.1:{remote}', '--state-dir', str(root / 'hub')],
            env={**env, 'TOKEN_MONITOR_RUST_HUB_SECRET': remote_secret}, cwd=root,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        app = subprocess.Popen(
            command(exe, scanner, own), env={**env, 'TOKEN_MONITOR_RUST_HUB_SECRET': own_secret},
            cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        events = wb.RenderEvents(app)
        try:
            def ready(port, secret):
                now = periods(port, secret)
                return all(now[name]['costUsd'] for name in now)

            wait_until(lambda: ready(own, own_secret), 60, 'The first full scan did not finish')
            saved(app, events, 'save', name='Remote', address=f'http://127.0.0.1:{remote}',
                  secret=remote_secret)
            saved(app, events, 'share_usage', enabled=True)
            wait_until(lambda: ready(remote, remote_secret), 15, 'The first upload did not arrive')

            turns = samples = 0
            missing = dict.fromkeys(('month', 'allTime', 'todayCost', 'monthCost'), 0)
            end, following = time.monotonic() + seconds, 0
            while time.monotonic() < end:
                if time.monotonic() >= following:
                    turns += 1
                    now = datetime.now().astimezone()
                    wb.json_lines(claude, [wb.claude_turn(now, session, 1000 + turns)], 'a')
                    wb.json_lines(codex, [wb.codex_turn(now, turns + 1)], 'a')
                    following = time.monotonic() + 1
                now = periods(remote, remote_secret)
                samples += 1
                missing['month'] += now['month']['totalTokens'] is None
                missing['allTime'] += now['allTime']['totalTokens'] is None
                missing['todayCost'] += not now['today']['costUsd']
                missing['monthCost'] += not now['month']['costUsd']
                time.sleep(0.15)

            tokens = START_TOKENS + STEP_TOKENS * turns
            wait_until(lambda: periods(remote, remote_secret)['today']['totalTokens'] == tokens,
                       15, 'Today did not reach the generated total')
            time.sleep(1)
            followed = periods(remote, remote_secret)
            quit_app(app)
            rescanned = full_scan(exe, scanner, root, env)
            expected = {'totalTokens': tokens, 'costUsd': CLAUDE_TURN_USD * (START_TURNS + turns)}
            return {
                'executable': hashlib.sha256(exe.read_bytes()).hexdigest(),
                'scanner': hashlib.sha256(scanner.read_bytes()).hexdigest(),
                'turns': turns, 'samples': samples, 'missingSamples': missing,
                'todayMatchesFixture': all(same(followed['today'][key], value)
                                           for key, value in expected.items()),
                'matchesFullScan': {name: same(followed[name], rescanned[name])
                                    for name in rescanned},
                'followed': followed, 'rescanned': rescanned,
            }
        finally:
            if app.poll() is None:
                quit_app(app)
            server.kill()
            server.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--hub', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--seconds', type=int, default=22)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    result = run(args.exe.resolve(), args.hub.resolve(), args.scanner.resolve(), args.seconds)
    text = json.dumps(result, indent=2) + '\n'
    if args.output:
        args.output.write_text(text, encoding='utf-8')
    print(text, end='')
    if (any(result['missingSamples'].values()) or not result['todayMatchesFixture']
            or not all(result['matchesFullScan'].values())):
        raise SystemExit('Cost or wider totals did not follow Today')


if __name__ == '__main__':
    main()
