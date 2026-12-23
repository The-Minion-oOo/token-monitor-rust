"""Replay saved Windows Hub profiles with separate Rust and Javis credentials."""

import argparse
from datetime import datetime
import json
import os
from pathlib import Path
import platform
from queue import Empty
import secrets
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import (
    RenderEvents, claude_turn, iso, json_lines, port_for_run, roots_and_settings,
    send_command, write_fixture,
)
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, request, sha, today


def after_event(events, start, kind, expected, profile=None):
    deadline = time.perf_counter() + 35
    last = None
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        received, value = item
        if received < start or value['event'] != kind:
            continue
        last = value
        if profile is not None and value['profile'] != profile:
            raise AssertionError(f'Received data for another Hub profile: {value}')
        if all(value.get(key) == item for key, item in expected.items()):
            return received, value
    raise TimeoutError(f'Expected {kind} {expected}. Last event {last}')


def dashboard_trends(process, events, period, breakdown, days):
    """Shows a range on the Dashboard window's Trends page and checks its names and days."""
    tokens = {}
    for models in days.values():
        for name, count in models.items():
            tokens[name] = tokens.get(name, 0) + count
    rows = {day: sum(models.values()) for day, models in days.items() if models}
    start = time.perf_counter()
    query = {'period': period, 'breakdown': breakdown}
    send_command(process, 'dashboard-window-controls ' + json.dumps({'query': query}))
    last = None
    while True:
        try:
            _, event = after_event(events, start, 'separatetrends', {})
        except TimeoutError as error:
            raise TimeoutError(f'{error}. Expected {tokens} and {rows}, last {last}') from error
        last = event['presentation']
        shown = {day: row['tokens'] for day, row in (last['ledger'] or {'rows': {}})['rows'].items()}
        if (last['query']['period'], last['days'], last['tokens'], shown) == (period, len(days), tokens, rows):
            return


def client_state(events, start, status, total, profile):
    return after_event(events, start, 'hubclient',
                       {'status': status, 'today': total, 'profile': profile}, profile)[0]


def saved(process, events, action, **fields):
    start = time.perf_counter()
    payload = json.dumps({'action': action, **fields})
    send_command(process, f'saved-hub {payload}')
    received, result = after_event(events, start, 'hubprofiles', {'error': False})
    return start, received, result


def quit_client(process):
    send_command(process, 'quit')
    assert process.wait(timeout=15) == 0


def ingest(port, secret, total):
    request(port, '/api/ingest', secret, {
        'deviceId': 'desktop-client-fixture', 'name': 'Desktop client fixture',
        'updatedAt': iso(datetime.now().astimezone()),
        'today': {'totalTokens': total, 'clients': {'codex': total}},
    })


def replay(args, root):
    rust_root, javis_root, client_root = (root / name for name in ('rust', 'javis', 'client'))
    _, rust_env = roots_and_settings(rust_root)
    _, rust_log, rust_session, _ = write_fixture(rust_root, 'small')
    _, client_env = roots_and_settings(client_root)
    _, client_log, client_session, _ = write_fixture(client_root, 'small')
    javis_root.mkdir()
    for turn in (2, 3):
        json_lines(client_log, [claude_turn(datetime.now().astimezone(), client_session, turn)], 'a')

    rust_port, javis_port, client_port = (port_for_run() for _ in range(3))
    rust_secret, javis_secret, client_secret = (secrets.token_urlsafe(24) for _ in range(3))
    rust_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = rust_secret
    client_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = client_secret
    javis_env = dict(os.environ, TOKEN_MONITOR_SECRET=javis_secret)
    addresses = [f'http://127.0.0.1:{port}' for port in (rust_port, javis_port)]
    node = ['node', '-e', JAVIS_HUB, str(args.reference), str(javis_port),
            str(javis_root / 'devices.json'), '100']
    launch = command(args.exe, args.scanner, client_port)
    profile_file = Path(client_env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-profiles.json'

    def profile_data():
        raw = profile_file.read_text(encoding='utf-8')
        assert all(secret not in raw for secret in (rust_secret, javis_secret, client_secret))
        return json.loads(raw)

    def local():
        assert today(client_port, client_secret) == 770

    def wrong_credential(process, events, address, secret):
        start = time.perf_counter()
        send_command(process, f'connect-hub {address} {secret}')
        received = client_state(events, start, 'unauthorized', None, None)
        assert not profile_data()['resume']
        return round((received - start) * 1000, 1)

    with host(command(args.exe, args.scanner, rust_port), rust_root, rust_env) as rust, \
            host(node, javis_root, javis_env) as javis:
        ready(rust_port, rust_secret, 350, 'Rust Hub', rust)
        ready(javis_port, javis_secret, 100, 'Javis Hub', javis)

        def first_client(process):
            events = RenderEvents(process)
            ready(client_port, client_secret, 770, 'client local Hub', process)
            start, marker, result = saved(process, events, 'save', name='Rust Hub',
                                         address=addresses[0], secret=rust_secret)
            first_id = result['selected']
            first_ms = (client_state(events, marker, 'connected', 350, first_id) - start) * 1000
            start, marker, result = saved(process, events, 'save', name='Javis Hub',
                                         address=addresses[1], secret=javis_secret)
            second_id = result['selected']
            assert result['ids'] == [first_id, second_id]
            second_ms = (client_state(events, marker, 'connected', 100, second_id) - start) * 1000

            json_lines(rust_log, [claude_turn(datetime.now().astimezone(), rust_session, 2)], 'a')
            ready(rust_port, rust_secret, 560, 'inactive Rust Hub', rust)
            start = time.perf_counter()
            ingest(javis_port, javis_secret, 210)
            client_state(events, start, 'connected', 210, second_id)
            start, marker, result = saved(process, events, 'select', id=first_id)
            assert result['selected'] == result['active'] == first_id
            switch_ms = (client_state(events, marker, 'connected', 560, first_id) - start) * 1000
            local()

            wrong_ms = [wrong_credential(process, events, addresses[1], rust_secret),
                        wrong_credential(process, events, addresses[0], javis_secret)]
            _, marker, _ = saved(process, events, 'select', id=first_id)
            client_state(events, marker, 'connected', 560, first_id)

            start = time.perf_counter()
            rust.terminate()
            rust.wait(timeout=10)
            client_state(events, start, 'reconnecting', 560, first_id)
            start, marker, _ = saved(process, events, 'select', id=second_id)
            retry_switch_ms = (client_state(events, marker, 'connected', 210, second_id) - start) * 1000
            local()
            assert profile_data()['selected'] == second_id and profile_data()['resume']
            quit_client(process)
            return first_id, second_id, {
                'save_rust_ms': round(first_ms, 1),
                'save_javis_ms': round(second_ms, 1),
                'switch_to_rust_ms': round(switch_ms, 1),
                'switch_while_rust_retries_ms': round(retry_switch_ms, 1),
                'crossed_secret_rejection_ms': wrong_ms,
            }

        first_id, second_id, results = run_app(client_root, client_env, launch, first_client, True)
        restarted_at = time.perf_counter()

        def restarted_client(process):
            events = RenderEvents(process)
            resumed = client_state(events, restarted_at, 'connected', 210, second_id)
            ready(client_port, client_secret, 770, 'restarted local Hub', process)
            start = time.perf_counter()
            ingest(javis_port, javis_secret, 390)
            client_state(events, start, 'connected', 390, second_id)
            local()
            start = time.perf_counter()
            send_command(process, 'disconnect-hub')
            client_state(events, start, 'disconnected', None, None)
            assert profile_data()['selected'] == second_id and not profile_data()['resume']
            quit_client(process)
            return round((resumed - restarted_at) * 1000, 1)

        results['restart_to_saved_snapshot_ms'] = run_app(
            client_root, client_env, launch, restarted_client, True,
        )

        def reject_saved_secret(process):
            events = RenderEvents(process)
            _, _, result = saved(process, events, 'inspect')
            assert result['status'] == 'disconnected' and result['selected'] == second_id
            _, marker, result = saved(process, events, 'save', name='Wrong secret fixture',
                                      address=addresses[1], secret=rust_secret)
            bad_id = result['selected']
            client_state(events, marker, 'unauthorized', None, bad_id)
            assert profile_data()['selected'] == bad_id and not profile_data()['resume']
            quit_client(process)
            return bad_id

        bad_id = run_app(client_root, client_env, launch, reject_saved_secret, True)

        def remove_saved_hubs(process):
            events = RenderEvents(process)
            _, _, result = saved(process, events, 'inspect')
            assert result['status'] == 'disconnected' and result['active'] is None
            assert result['selected'] == bad_id and not profile_data()['resume']
            saved(process, events, 'remove', id=bad_id)
            _, marker, _ = saved(process, events, 'select', id=second_id)
            client_state(events, marker, 'connected', 390, second_id)
            _, marker, result = saved(process, events, 'remove', id=second_id)
            assert result['selected'] == first_id and result['active'] is None
            assert result['status'] == 'disconnected'
            client_state(events, marker, 'disconnected', None, None)
            _, _, result = saved(process, events, 'remove', id=first_id)
            assert result['ids'] == [] and result['selected'] is None
            assert profile_data()['hubs'] == [] and not profile_data()['resume']
            quit_client(process)

        run_app(client_root, client_env, launch, remove_saved_hubs, True)

        def reopened_empty(process):
            _, _, result = saved(process, RenderEvents(process), 'inspect')
            assert result['ids'] == [] and result['selected'] is None and result['active'] is None
            quit_client(process)

        run_app(client_root, client_env, launch, reopened_empty, True)
    results.update(
        rust_profile=[350, 560], javis_profile=[100, 210, 390], local_hub_today=770,
        crossed_secrets_rejected=True, switched_during_reconnect=True,
        disconnect_survived_restart=True, removal_survived_restart=True,
        stored_secrets_protected=True, rejected_saved_secret_paused_across_restart=True,
    )
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    args.exe = args.exe.resolve(strict=True)
    args.scanner = args.scanner.resolve(strict=True)
    args.reference = args.reference.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-saved-hub-replay-') as folder:
        results = replay(args, Path(folder))
    reference_test = args.reference / 'tests/electron/hubProfiles.test.js'
    reference = subprocess.run(['node', '--test', '--test-reporter=tap', str(reference_test)],
                               capture_output=True, check=True, text=True, timeout=20)
    assert '# tests 10' in reference.stdout and '# pass 10' in reference.stdout
    results.update(
        windows_build=platform.version(),
        app_exe_sha256=sha(args.exe),
        scanner_sha256=sha(args.scanner),
        reference_hub_sha256=sha(args.reference / 'src/hub/server.js'),
        reference_profile_suite_sha256=sha(reference_test),
        reference_profile_tests_passed=10,
    )
    args.output.write_text(json.dumps(results, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results, indent=2))


if __name__ == '__main__':
    main()
