"""Verify Windows Hub history and closed date ranges with generated usage."""

import argparse
from datetime import datetime, time as clock_time, timedelta, timezone
import json
import math
import os
from pathlib import Path
import platform
from queue import Empty
import secrets
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import urlopen
import uuid

from windows_activity import run_app
from windows_baseline import (
    RenderEvents, claude_turn, iso, json_lines, port_for_run, repeat_until,
    roots_and_settings, send_command, write_fixture,
)
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha, wait_state
from windows_multi_device_hub import call


JAVIS_HISTORY_HUB = JAVIS_HUB.replace(
    'today: { totalTokens: Number(total), clients: { codex: Number(total) } }',
    'today: { totalTokens: Number(total), clients: { codex: Number(total) } },'
    'allTime: { totalTokens: 560 }, historyAvailable: true,'
    'history: JSON.parse(process.env.TOKEN_MONITOR_FIXTURE_HISTORY)',
)


def report(first, through, values, costs):
    daily = [
        {'date': day.isoformat(), 'tokens': tokens, 'cost': cost,
         'perClient': {'claude': {'tokens': tokens, 'cost': cost}},
         'session': {'title': 'Private fixture title'}}
        for day, tokens, cost in zip((first, through), values, costs)
    ]
    monthly = {}
    for day in daily:
        month = day['date'][:7]
        row = monthly.setdefault(month, {'month': month, 'tokens': 0, 'cost': 0.0})
        row['tokens'] += day['tokens']
        row['cost'] += day['cost']
    return {
        'daily': daily,
        'monthly': list(monthly.values()),
        'dailyTotals': [{key: row[key] for key in ('date', 'tokens', 'cost')} for row in daily],
        'summary': {'activeDaysComplete': True},
    }


def upload_payload(name, first, through, values, costs):
    return {
        'deviceId': name, 'hostname': name,
        'updatedAt': datetime.now(timezone.utc).isoformat(),
        'today': {'totalTokens': values[1]}, 'allTime': {'totalTokens': sum(values)},
        'periodWindows': {'today': {'key': through.isoformat()}},
        'historyAvailable': True, 'history': report(first, through, values, costs),
    }


def check_history(port, secret, first, through, expected):
    code, body = call(port, secret, '/api/history')
    assert code == 200
    by_date = {day['date']: day for day in body['daily']}
    selected = [by_date[day.isoformat()] for day in (first, through)]
    actual = [(row['tokens'], round(row.get('cost', 0), 4)) for row in selected]
    assert actual == expected, actual
    return actual


def wait_history(events, after, first, through, expected, cost, complete):
    wanted = first.isoformat(), through.isoformat()
    deadline = time.perf_counter() + 22
    last = None
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        stamp, event = item
        if stamp < after or event['event'] != 'hubhistory' or (event['from'], event['through']) != wanted:
            continue
        last = event
        total = event['total']
        if (total and total['tokens'] == expected and math.isclose(total['cost'], cost, abs_tol=1e-8)
                and total['complete'] is complete):
            return {'tokens': expected, 'cost': round(cost, 4), 'complete': complete}
    raise TimeoutError(f'History for {wanted} was expected to be {expected} and complete={complete}. Last event {last}')


def missing_auth(port):
    try:
        with urlopen(f'http://127.0.0.1:{port}/api/history', timeout=4):
            raise AssertionError('History was served without a secret')
    except HTTPError as error:
        return error.code


def add_peer(port, secret, payload):
    status, ack = call(port, secret, '/api/ingest', payload, 'POST', minimal=True)
    assert status == 200 and ack['ok'] is True
    return ack


def replay(client, events, origin, first, through, rust):
    port, secret = origin
    a = upload_payload('history-a', first, through, (10, 5), (.10, .20))
    b = upload_payload('history-b', first, through, (20, 7), (.30, .40))
    add_peer(port, secret, a)
    add_peer(port, secret, b)
    assert missing_auth(port) == 401
    assert call(port, 'wrong-fixture-secret', '/api/history')[0] == 401
    check_history(port, secret, first, through, [(240, .4), (362, .6)])
    if rust:
        code, devices = call(port, secret, '/api/devices')
        assert code == 200
        by_id = {row['deviceId']: row for row in devices['devices']}
        assert [row['tokens'] for row in by_id['history-a']['history']['daily']] == [10, 5]
        assert by_id['history-b']['history']['daily'][0]['perClient']['claude']['tokens'] == 20
        assert 'Private fixture title' not in json.dumps(devices)

    mark = time.perf_counter()
    send_command(client, f'connect-hub http://127.0.0.1:{port} {secret}')
    wait_state(events, mark, 'connected', 362, 3)

    def select(start, end, expected, cost, complete=True):
        mark = time.perf_counter()
        send_command(client, f'hub-history {start} {end}')
        return wait_history(events, mark, start, end, expected, cost, complete)

    evidence = {}
    evidence['first'] = select(first, first, 240, .4)
    evidence['last'] = select(through, through, 362, .6)
    evidence['inclusive'] = select(first, through, 602, 1.0)

    mark = time.perf_counter()
    newer = upload_payload('history-a', first, through, (14, 5), (.15, .20))
    add_peer(port, secret, newer)
    evidence['replaced'] = wait_history(events, mark, first, through, 606, 1.05, True)

    mark = time.perf_counter()
    add_peer(port, secret, {**b, 'historyAvailable': False, 'history': None})
    evidence['partial'] = wait_history(events, mark, first, through, 579, .35, False)
    check_history(port, secret, first, through, [(224, .15), (355, .20)])

    add_peer(port, secret, {key: value for key, value in newer.items() if key != 'history'})
    check_history(port, secret, first, through, [(224, .15), (355, .20)])

    mark = time.perf_counter()
    add_peer(port, secret, b)
    evidence['restored'] = wait_history(events, mark, first, through, 606, 1.05, True)
    mark = time.perf_counter()
    assert call(port, secret, '/api/devices/history-b', method='DELETE')[0] == 200
    evidence['removed'] = wait_history(events, mark, first, through, 579, .35, True)
    return evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    for field in ('exe', 'scanner', 'reference'):
        setattr(args, field, getattr(args, field).resolve(strict=True))

    today = datetime.now().astimezone().date()
    yesterday = today - timedelta(days=1)
    with tempfile.TemporaryDirectory(prefix='token-monitor-history-hub-') as directory:
        root = Path(directory)
        rust_root = root / 'rust'
        javis_root = root / 'javis'
        javis_root.mkdir()
        _, rust_env = roots_and_settings(rust_root)
        write_fixture(rust_root, 'small')
        older = str(uuid.uuid4())
        old_stamp = datetime.combine(yesterday, clock_time(12)).astimezone()
        json_lines(rust_root / 'home/.claude/projects/benchmark' / f'{older}.jsonl',
                   [claude_turn(old_stamp, older, 1)])
        rust_port, javis_port = port_for_run(), port_for_run()
        rust_secret, javis_secret = secrets.token_urlsafe(24), secrets.token_urlsafe(24)
        rust_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = rust_secret
        reference_history = report(yesterday, today, (210, 350), (0, 0))
        for row in reference_history['daily']:
            row.pop('session')
        javis_env = dict(os.environ, TOKEN_MONITOR_SECRET=javis_secret,
                         TOKEN_MONITOR_FIXTURE_HISTORY=json.dumps(reference_history))
        args_javis = ['node', '-e', JAVIS_HISTORY_HUB, str(args.reference), str(javis_port),
                      str(javis_root / 'devices.json'), '350']
        client_root = root / 'client'
        _, client_env = roots_and_settings(client_root)
        write_fixture(client_root, 'small')

        with (host(command(args.exe, args.scanner, rust_port), rust_root, rust_env) as rust,
              host(args_javis, javis_root, javis_env) as javis):
            ready(rust_port, rust_secret, 350, 'Rust local Today', rust)
            ready(javis_port, javis_secret, 350, 'Javis local Today', javis)

            def rust_retained_yesterday():
                status, body = call(rust_port, rust_secret, '/api/history')
                if status == 200 and any(row['date'] == yesterday.isoformat() and row['tokens'] == 210
                                         for row in body['daily']):
                    return True

            repeat_until(rust_retained_yesterday, 'Rust retained Yesterday', rust, timeout=30)

            def collect(client):
                events = RenderEvents(client)
                rust_result = replay(client, events, (rust_port, rust_secret), yesterday, today, True)
                javis_result = replay(client, events, (javis_port, javis_secret), yesterday, today, False)
                assert rust_result == javis_result

                add_peer(rust_port, rust_secret, upload_payload('history-a', yesterday, today,
                                                              (100, 5), (.70, .20)))
                mark = time.perf_counter()
                send_command(client, f'connect-hub http://127.0.0.1:{rust_port} {rust_secret}')
                wait_state(events, mark, 'connected', 355, 2)
                mark = time.perf_counter()
                send_command(client, f'hub-history {yesterday} {today}')
                switched = wait_history(events, mark, yesterday, today, 665, .9, True)
                send_command(client, 'quit')
                assert client.wait(timeout=15) == 0
                return {'rust_hub': rust_result, 'javis_node_hub': javis_result,
                        'windows_client_after_switch': switched}

            results = run_app(client_root, client_env,
                              [str(args.exe), '--benchmark', '--scanner', str(args.scanner)], collect, True)
    results.update(
        windows_build=platform.version(),
        from_date=yesterday.isoformat(), through_date=today.isoformat(),
        app_exe_sha256=sha(args.exe), scanner_sha256=sha(args.scanner),
        reference_hub_sha256=sha(args.reference / 'src/hub/server.js'),
        reference_history_sha256=sha(args.reference / 'src/shared/history.js'),
    )
    args.output.write_text(json.dumps(results, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results, indent=2))


if __name__ == '__main__':
    main()
