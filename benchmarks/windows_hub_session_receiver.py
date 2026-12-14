"""Check the Windows Sessions receiver against the Rust and pinned Javis Hubs."""

import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import platform
import secrets
import tempfile
import time
import uuid

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, roots_and_settings, send_command, write_fixture
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha, wait_state
from windows_hub_shared_settings import await_event
from windows_multi_device_hub import call


OWNER = '00000000-0000-4000-8000-000000000001'
DEVICE = 'session-reader-fixture'
OTHER = 'other-session-reader-fixture'


def windows(today):
    return {'yesterday': (today - timedelta(days=1), today - timedelta(days=1)),
            'week': (today - timedelta(days=today.weekday()), today),
            'last7': (today - timedelta(days=6), today),
            'last30': (today - timedelta(days=29), today)}


def publish(port, secret, device, today, count, total, *, titled=False, daily=False, large=False):
    generation = None
    if titled:
        status, response = call(port, secret, '/api/sync/titles/' + device,
                                {'enabled': True, 'owner': OWNER, 'claim': True}, 'PUT')
        assert status == 200
        generation = response['generation']
    stamp = datetime.now(timezone.utc).isoformat(timespec='milliseconds').replace('+00:00', 'Z')
    summary = {'deviceId': device, 'hostname': 'Generated device', 'updatedAt': stamp,
               'today': {'totalTokens': 9, 'clients': {'claude': 9}},
               'periodWindows': {'today': {'key': today.isoformat(),
                                          'endsAt': (today + timedelta(days=1)).isoformat() + 'T00:00:00Z'}}}
    assert call(port, secret, '/api/ingest', summary, 'POST')[0] == 200

    details, pages = {}, []
    dates = ([(today - timedelta(days=offset)) for offset in range(30, -1, -1)] if daily else None)
    periods = {day.isoformat(): (day, day) for day in dates} if daily else windows(today)
    for name, dates in periods.items():
        empty = device == OTHER and name == 'yesterday'
        rows = 0 if empty else count
        details[name] = {'start': dates[0].isoformat(), 'end': dates[1].isoformat(),
                         'totals': {'totalTokens': 0 if empty else total}, 'sessions': rows,
                         'projects': 0, 'firstPage': len(pages), 'pageCount': rows}
        for index in range(rows):
            identity = f'generated-{name}-{index}'
            row = {'client': 'claude', 'sessionId': identity, 'totalTokens': 6, 'lastUsedAt': stamp,
                   'latestModel': 'fixture-model', 'preview': 'Generated private preview'}
            if titled:
                row['title'] = f'Generated title {index}'
            pages.append([[name, 'sessions', 'claude:' + identity, row]])
    route = '/api/fixed-ranges?deviceId=' + device
    revision = str(uuid.uuid4())
    if large:
        details['last7']['totals']['models'] = {f'fixture-{n}-' + 'm' * 212: 1 for n in range(2600)}
        assert len(json.dumps(details).encode('utf-8')) > 512 * 1024
    for index, rows in enumerate(pages or [[]]):
        payload = {'observedAt': stamp, 'revision': revision, 'page': index, 'rows': rows}
        if generation is not None:
            payload['sessionTitleSyncGeneration'] = generation
        if index == 0:
            payload.update(ranges=details, totalPages=len(pages))
        assert call(port, secret, route, payload, 'PUT') == (200, {'complete': index + 1 >= len(pages)})


def read(client, events, device, name, dates, count, total, titles=0):
    since = time.perf_counter()
    send_command(client, 'hub-sessions ' + json.dumps(
        {'device': device, 'range': name, 'titles': titles != 0}))
    event = await_event(events, since, f'{name} on {device}', lambda event:
                        event['event'] == 'hubsessions' and event['range'] == name
                        and event['status'] in ('ready', 'error'))
    assert event['status'] == 'ready', event
    assert (event['count'], event['total'], event['titles']) == (count, total, titles), event
    assert event['dates'] == [day.isoformat() for day in dates], event


def verify(args, client, root, mode):
    port, secret = port_for_run(), secrets.token_urlsafe(24)
    if mode == 'rust':
        _, env = roots_and_settings(root)
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        argv = command(args.exe, args.scanner, port) + ['--hub-session-titles']
    else:
        root.mkdir()
        env = dict(os.environ, TOKEN_MONITOR_SECRET=secret)
        script = JAVIS_HUB.replace('dataFile: state', 'dataFile: state, syncSessionTitles: true')
        argv = ['node', '-e', script, str(args.reference), str(port), str(root / 'devices.json'), '0']

    today = datetime.now(timezone.utc).date()
    date_ranges = windows(today)
    events = RenderEvents(client)
    with host(argv, root, env) as process:
        ready(port, secret, 0, mode, process)
        publish(port, secret, DEVICE, today, 2, 42, titled=True)
        publish(port, secret, OTHER, today, 1, 129)
        mark = time.perf_counter()
        send_command(client, f'connect-hub http://127.0.0.1:{port} {secret}')
        wait_state(events, mark, 'connected', 18, 3)
        for name, dates in date_ranges.items():
            read(client, events, DEVICE, name, dates, 2, 42)
        read(client, events, DEVICE, 'last7', date_ranges['last7'], 2, 42)
        read(client, events, DEVICE, 'last7', date_ranges['last7'], 2, 42, titles=2)

        mark = time.perf_counter()
        assert call(port, secret, '/api/sync/titles/' + DEVICE,
                    {'enabled': False, 'owner': OWNER}, 'PUT')[0] == 200
        removed = await_event(events, mark, 'revoked range', lambda event:
                              event['event'] == 'hubsessions' and event['status'] == 'unavailable')
        assert removed['titles'] is None and removed['count'] is None, removed
        mark = time.perf_counter()
        assert call(port, secret, '/api/devices/' + DEVICE, method='DELETE')[0] == 200
        wait_state(events, mark, 'connected', 9, 2)
        mark = time.perf_counter()
        publish(port, secret, DEVICE, today, 2, 42, titled=True)
        replacement = await_event(events, mark, 'replacement device', lambda event:
                                  event['event'] == 'hubsessions' and event['status'] == 'ready')
        assert (replacement['count'], replacement['titles']) == (2, 0), replacement
        read(client, events, OTHER, 'last7', date_ranges['last7'], 1, 129)
        read(client, events, OTHER, 'yesterday', date_ranges['yesterday'], 0, 0)
        if mode == 'javis':
            publish(port, secret, 'daily-session-reader-fixture', today, 1, 6, daily=True)
            read(client, events, 'daily-session-reader-fixture', 'last7', date_ranges['last7'], 7, 42)
        else:
            publish(port, secret, OTHER, today, 0, 600, large=True)
            read(client, events, OTHER, 'last7', date_ranges['last7'], 0, 600)
        mark = time.perf_counter()
        send_command(client, 'disconnect-hub')
        wait_state(events, mark, 'disconnected', None, None)
        mark = time.perf_counter()
        send_command(client, 'hub-sessions ' + json.dumps({'device': None, 'range': 'last7'}))
        await_event(events, mark, 'local session history', lambda event:
                    event['event'] == 'sessions' and event['matches'] > 0)
    return {'named_ranges': len(date_ranges), 'multipage_sessions': 2, 'named_tokens': 42,
            'other_device_tokens': 129, 'title_revocation_cleared': True, 'empty_range': True,
            'replacement_titles_hidden': True,
            'local_restored': True, 'daily_through_named_view': mode == 'javis',
            'large_manifest': mode == 'rust'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    for key in ('exe', 'scanner', 'reference', 'output'):
        parser.add_argument(f'--{key}', type=Path, required=True)
    args = parser.parse_args()
    for key in ('exe', 'scanner', 'reference'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256

    with tempfile.TemporaryDirectory(prefix='token-monitor-session-receiver-') as directory:
        root = Path(directory)
        result = {}
        for mode in ('rust', 'javis'):
            client = root / (mode + '-client')
            _, env = roots_and_settings(client)
            write_fixture(client, 'small')
            argv = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
            result[mode] = run_app(client, env, argv, lambda process:
                                   verify(args, process, root / mode, mode), True)
    result.update(windows_build=platform.version(), app_exe_sha256=sha(args.exe),
                  scanner_sha256=sha(args.scanner),
                  reference_hub_sha256=sha(args.reference / 'src/hub/server.js'))
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
