"""Replay concurrent shared settings edits from two Windows clients."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import platform
from queue import Empty
import secrets
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import urlopen

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, roots_and_settings, send_command
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha, wait_state
from windows_multi_device_hub import call


KINDS = ['modelAliases', 'customPricing', 'limitAccountPresentation']
PREFIX = '/api/sync/settings/'
FIXTURES = {
    'modelAliases': {
        'first': {'modelAliases': {'gpt-5.4': 'Daily Codex'}, 'modelAliasGrouping': 'duplicates'},
        'second': {'modelAliases': {'gpt-5.4': 'Daily Codex', 'claude-sonnet-4-6': 'Daily Claude'},
                   'modelAliasGrouping': 'prefix'},
        'empty': {'modelAliases': {}, 'modelAliasGrouping': 'off'},
        'invalid': {'modelAliases': {'gpt_5.4': 'gpt-5.4'}, 'modelAliasGrouping': 'off'},
    },
    'customPricing': {
        'first': [{'modelId': 'fixture-free', 'inputPerM': 0, 'outputPerM': None}],
        'second': [{'modelId': 'fixture-free', 'inputPerM': 0},
                   {'modelId': 'fixture-paid', 'inputPerM': 1.23, 'outputPerM': 4.56}],
        'empty': [],
        'invalid': [{'modelId': 'fixture-bad', 'inputPerM': -1}],
    },
    'limitAccountPresentation': {
        'first': {'codex': {'labels': {'slot-a': 'Private sync fixture'}, 'order': ['slot-a']}},
        'second': {'codex': {'labels': {'slot-a': 'Private sync fixture', 'slot-b': 'Daily account'},
                            'order': ['slot-b', 'slot-a']},
                   'antigravity': {'labels': {'slot-c': 'Work'}, 'order': ['slot-c'],
                                   'planLabels': {'slot-c': 'Team'}}},
        'empty': {},
        'invalid': {'codex': {'labels': {'slot-a': 'private@example.invalid'}, 'order': ['slot-a']}},
    },
}


def await_event(events, mark, description, consumes):
    deadline = time.perf_counter() + 30
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        stamp, event = item
        if stamp >= mark and consumes(event):
            return event
    raise TimeoutError(f'Expected {description}')


def perform(client, events, kind, action, status, revision, value, edit=None):
    body = {'kind': kind, 'action': action}
    if edit is not None:
        body.update(base_revision=edit[0], value=edit[1])
    mark = time.perf_counter()
    send_command(client, 'hub-shared-settings ' + json.dumps(body))
    event = await_event(events, mark, f'{kind} {status} revision {revision}',
                        lambda event: event['event'] == 'hubsharedsettings' and event['kind'] == kind)
    doc = event['document']
    assert event['status'] == status and doc['revision'] == revision and doc['value'] == value, event
    return doc


def auth_missing(port, route):
    try:
        with urlopen(f'http://127.0.0.1:{port}{route}', timeout=4):
            raise AssertionError('Shared settings were available without a Hub secret')
    except HTTPError as error:
        return error.code


def verify(port, secret, client_a, client_b):
    events_a, events_b = RenderEvents(client_a), RenderEvents(client_b)
    secret_key = 'wrong-fixture-secret'
    for route in ['/api/sync/content', PREFIX + KINDS[0]]:
        assert auth_missing(port, route) == 401
        assert call(port, secret_key, route)[0] == 401
    status, caps = call(port, secret, '/api/sync/content')
    assert status == 200 and caps['version'] == 1 and caps['sharedSettings'] is True
    for client, events in [(client_a, events_a), (client_b, events_b)]:
        mark = time.perf_counter()
        send_command(client, f'connect-hub http://127.0.0.1:{port} {secret}')
        wait_state(events, mark, 'connected', 0, 1)

    report = {}
    stored = {}
    for index, kind in enumerate(KINDS):
        fixture = FIXTURES[kind]
        route = PREFIX + kind
        first = fixture['first']
        first_expected = [{'modelId': 'fixture-free', 'inputPerM': 0}] if kind == 'customPricing' else first
        final = fixture['second']
        perform(client_a, events_a, kind, 'read', 'read', 0, None)
        perform(client_b, events_b, kind, 'read', 'read', 0, None)
        mark = time.perf_counter()
        perform(client_a, events_a, kind, 'save', 'saved', 1, first_expected, (0, first))
        await_event(events_b, mark, f'{kind} live revision 1 from the other client',
                    lambda event: event['event'] == 'hubclient'
                    and (event.get('settings_revisions') or [None] * 3)[index] == 1)
        perform(client_b, events_b, kind, 'save', 'conflict', 1, first_expected, (0, final))
        perform(client_b, events_b, kind, 'read', 'read', 1, first_expected)
        perform(client_b, events_b, kind, 'save', 'saved', 2, final, (1, final))
        perform(client_a, events_a, kind, 'read', 'read', 2, final)

        malformed = {'baseRevision': 2, 'value': fixture['invalid']}
        assert call(port, secret, route, malformed, 'PUT')[0] == 400
        assert call(port, secret, route)[1]['revision'] == 2
        stale = call(port, secret, route, {'baseRevision': 1, 'value': final}, 'PUT')
        assert stale[0] == 409 and stale[1]['error'] == 'stale_write'
        assert stale[1]['revision'] == 2 and stale[1]['value'] == final and 'ok' not in stale[1]
        perform(client_a, events_a, kind, 'save', 'saved', 3, fixture['empty'], (2, fixture['empty']))
        perform(client_b, events_b, kind, 'read', 'read', 3, fixture['empty'])
        perform(client_b, events_b, kind, 'save', 'saved', 4, final, (3, final))

        def race():
            return call(port, secret, route, {'baseRevision': 4, 'value': final}, 'PUT')[0]

        with ThreadPoolExecutor(max_workers=2) as pool:
            futures = [pool.submit(race) for _ in range(2)]
            race_codes = sorted(job.result(timeout=8) for job in futures)
        assert race_codes == [200, 409], race_codes
        stored[kind] = call(port, secret, route)[1]
        assert stored[kind]['revision'] == 5 and stored[kind]['value'] == final
        report[kind] = {'first_revision': 1, 'stale_write': 409, 'reconciled_revision': 2,
                        'clear_revision': 3, 'concurrent_statuses': race_codes, 'stored_revision': 5}

    status, stats = call(port, secret, '/api/stats')
    assert status == 200 and stats['syncSettingsRevisions'] == dict.fromkeys(KINDS, 5)
    stats_json = json.dumps(stats)
    for private in ['Private sync fixture', 'fixture-paid', 'Daily Claude', 'slot-a', secret]:
        assert private not in stats_json
    for client in [client_a, client_b]:
        send_command(client, 'quit')
        assert client.wait(timeout=15) == 0
    return report, stored


def replay(args, root, mode):
    root.mkdir()
    port, secret = port_for_run(), secrets.token_urlsafe(24)
    if mode == 'rust':
        _, env = roots_and_settings(root)
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        argv = command(args.exe, args.scanner, port)
    else:
        env = dict(os.environ, TOKEN_MONITOR_SECRET=secret)
        argv = ['node', '-e', JAVIS_HUB, str(args.reference), str(port), str(root / 'devices.json'), '0']
    first_root, second_root = root / 'first-client', root / 'second-client'
    _, first_env = roots_and_settings(first_root)
    _, second_env = roots_and_settings(second_root)
    client_argv = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
    with host(argv, root, env) as process:
        ready(port, secret, 0, f'{mode} Hub', process)
        def collect_first(first):
            return run_app(second_root, second_env, client_argv,
                           lambda second: verify(port, secret, first, second), True)
        results, saved = run_app(first_root, first_env, client_argv, collect_first, True)

    with host(argv, root, env) as process:
        ready(port, secret, 0, f'restarted {mode} Hub', process)
        for kind, expected in saved.items():
            status, actual = call(port, secret, PREFIX + kind)
            assert status == 200 and actual == expected
    results['restart_retained_all_documents'] = True
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    for field in ('exe', 'scanner', 'reference'):
        setattr(args, field, getattr(args, field).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix='token-monitor-shared-settings-') as folder:
        root = Path(folder)
        rust = replay(args, root / 'rust', 'rust')
        javis = replay(args, root / 'javis', 'javis')
    assert rust == javis
    results = {
        'rust_hub': rust, 'javis_node_hub': javis, 'windows_build': platform.version(),
        'app_exe_sha256': sha(args.exe), 'scanner_sha256': sha(args.scanner),
        'reference_hub_sha256': sha(args.reference / 'src/hub/server.js'),
        'reference_settings_sha256': sha(args.reference / 'src/shared/syncContent.js'),
    }
    args.output.write_text(json.dumps(results, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results, indent=2))


if __name__ == '__main__':
    main()
