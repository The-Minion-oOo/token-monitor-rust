"""Check device totals, client views, and removal with private loopback Hubs."""

import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import platform
from queue import Empty
import secrets
import subprocess
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, roots_and_settings, send_command, write_fixture
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha
from windows_hub import receive_total, subscribe


REFERENCE_CLOCK = """
const assert = require('node:assert/strict');
const path = require('node:path');
const { aggregateDevices } = require(path.join(process.argv[1], 'src/shared/usage.js'));
const receivedAt = '2027-01-01T00:05:00Z';
const device = {
    deviceId: 'clock-fixture', receivedAt, updatedAt: '2026-12-31T23:50:00Z',
    syncUploadIntervalMs: 1200000,
    today: { totalTokens: 100, clients: { codex: 100 } },
    month: { totalTokens: 200 }, allTime: { totalTokens: 300 },
    periodWindows: {
        today: { endsAt: '2027-01-01T06:00:00Z' },
        month: { endsAt: '2027-01-01T06:00:00Z' },
    },
};
function at(time) {
    const view = aggregateDevices([device], 600000, Date.parse(time));
    return { stale: view.devices[0].stale, today: view.periods.today.totalTokens,
             month: view.periods.month.totalTokens, lifetime: view.periods.allTime.totalTokens };
}
const lease = at('2027-01-01T00:45:00Z');
const stale = at('2027-01-01T00:46:00Z');
const expired = at('2027-01-01T06:00:00Z');
assert.deepEqual(lease, {stale:false, today:100, month:200, lifetime:300});
assert.deepEqual(stale, {stale:true, today:100, month:200, lifetime:300});
assert.deepEqual(expired, {stale:true, today:0, month:0, lifetime:300});
console.log(JSON.stringify({ lease, stale, expired }));
"""


def call(port, secret, path, payload=None, method='GET', minimal=False):
    headers = {'Authorization': 'Bearer ' + secret}
    if minimal:
        headers['x-token-monitor-response'] = 'minimal'
    data = None
    if payload is not None:
        headers.update({'Content-Type': 'application/json', 'x-token-monitor-upload': '1'})
        data = json.dumps(payload).encode('utf-8')
    request = Request(f'http://127.0.0.1:{port}{path}', data=data, headers=headers, method=method)
    try:
        with urlopen(request, timeout=5) as reply:
            return reply.status, json.load(reply)
    except HTTPError as error:
        with error:
            return error.code, json.load(error)


def wait_devices(events, mark, total, ids):
    deadline = time.perf_counter() + 30
    last = None
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        stamp, event = item
        if stamp < mark or event['event'] != 'hubclient':
            continue
        last = event
        if (event['status'], event['today'], event['device_ids']) == ('connected', total, ids):
            return
    raise TimeoutError(f'Expected {total} on {ids}; last device event: {last}')


def replay(args, root, process, port, secret, expected_tag):
    client_root = root / 'client'
    _, env = roots_and_settings(client_root)
    write_fixture(client_root, 'small')
    command_line = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
    authenticated = {
        'Authorization': 'Bearer ' + secret,
        'Accept': 'text/event-stream',
        'x-token-monitor-stream': '4',
    }
    request = Request(f'http://127.0.0.1:{port}/api/stats/stream', headers=authenticated)
    last_collected = datetime.now(timezone.utc)
    expires = last_collected + timedelta(days=1)

    def payload(identifier, value, limits_only=False):
        return {
            'deviceId': identifier, 'hostname': 'Same generated name',
            'updatedAt': datetime.now(timezone.utc).isoformat().replace('+00:00', 'Z'),
            'limitsOnly': limits_only,
            'today': {'totalTokens': value, 'clients': {'codex': value},
                      'sessions': {'codex:shared': {'client': 'codex', 'sessionId': 'shared',
                                                     'totalTokens': value, 'title': 'fixture text'}}},
            'periodWindows': {'today': {'endsAt': expires.isoformat().replace('+00:00', 'Z')}},
        }

    def collect(client):
        events = RenderEvents(client)
        sequence = []
        download = {}
        with subscribe(request, process) as stream:
            def check(total, ids, mark=None):
                if mark is None:
                    mark = time.perf_counter()
                receive_total(stream, total, download)
                code, stats = call(port, secret, '/api/stats')
                assert code == 200 and stats['periods']['today']['totalTokens'] == total
                assert [row['deviceId'] for row in stats['devices']] == ids
                code, devices = call(port, secret, '/api/devices')
                assert code == 200
                assert sorted(row['deviceId'] for row in devices['devices']) == ids
                code, health = call(port, secret, '/api/health')
                assert code == 200 and health['deviceCount'] == len(ids)
                assert 'fixture text' not in json.dumps(stats)
                wait_devices(events, mark, total, ids)
                sequence.append({'today': total, 'devices': ids})
                return stats

            ids = ['rust-desktop']
            mark = time.perf_counter()
            send_command(client, f'connect-hub http://127.0.0.1:{port} {secret}')
            check(350, ids, mark)

            mark = time.perf_counter()
            code, ack = call(port, secret, '/api/ingest', payload('producer-a', 100), 'POST')
            assert code == 200 and ack['stats']['periods']['today']['totalTokens'] == 450
            check(450, ['producer-a', *ids], mark)

            mark = time.perf_counter()
            legacy = payload('producer-b', 40)
            legacy['today'] = {'total_tokens': 40, 'output_tokens': 13, 'cost_usd': 0.01,
                               'capabilities': {'tokenComponents': False}}
            code, ack = call(port, secret, '/api/ingest', legacy, 'POST')
            assert code == 200
            assert [row['hostname'] for row in ack['stats']['devices'] if row['deviceId'] in
                    ('producer-a', 'producer-b')] == ['Same generated name'] * 2
            peers = ['producer-a', 'producer-b', *ids]
            stats = check(490, peers, mark)
            period = next(row for row in stats['devices'] if row['deviceId'] == 'producer-b')['periods']['today']
            components = {key: period[key] for key in
                          ('totalTokens', 'outputTokens', 'unclassifiedTokens', 'costUsd')}
            assert components == {'totalTokens': 40, 'outputTokens': 13,
                                  'unclassifiedTokens': 27, 'costUsd': 0.01}

            mark = time.perf_counter()
            code, ack = call(port, secret, '/api/ingest', payload('producer-a', 110), 'POST')
            assert code == 200
            check(500, peers, mark)

            time.sleep(0.05)
            mark = time.perf_counter()
            code, ack = call(port, secret, '/api/ingest',
                             payload('producer-a', 999, limits_only=True), 'POST')
            assert code == 200 and ack['stats']['periods']['today']['totalTokens'] == 500
            revision = ack['upload']['revision']
            check(500, peers, mark)

            mark = time.perf_counter()
            send_command(client, 'remove-hub-device producer-a')
            check(390, ['producer-b', *ids], mark)
            stale = {'deviceId': 'producer-a', 'baseRevision': revision,
                     'patch': [{'op': 'replace', 'path': '/today/totalTokens', 'value': 120}]}
            code, response = call(port, secret, '/api/ingest/delta', stale, 'POST')
            assert code == 409 and response['error'] == 'upload_baseline_mismatch'
            assert call(port, secret, '/api/stats')[1]['periods']['today']['totalTokens'] == 390

            mark = time.perf_counter()
            code, _ = call(port, secret, '/api/ingest', payload('producer-a', 120), 'POST')
            assert code == 200
            check(510, peers, mark)
            if expected_tag == 'Rust':
                code, _ = call(port, secret, '/api/devices/rust-desktop', method='DELETE')
                assert code == 400
                assert call(port, secret, '/api/stats')[1]['periods']['today']['totalTokens'] == 510

        send_command(client, 'quit')
        assert client.wait(timeout=15) == 0
        return {'snapshots': sequence, 'old_delta_after_removal': 409, 'legacy_period': components}

    return run_app(client_root, env, command_line, collect, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    for field in ('exe', 'scanner', 'reference'):
        setattr(args, field, getattr(args, field).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix='token-monitor-multi-device-') as directory:
        root = Path(directory)
        rust = root / 'rust'
        _, env = roots_and_settings(rust)
        _, _, _, expected = write_fixture(rust, 'small')
        assert expected == 350
        port, secret = port_for_run(), secrets.token_urlsafe(24)
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        with host(command(args.exe, args.scanner, port), rust, env) as process:
            ready(port, secret, expected, 'Rust Hub', process)
            rust_replay = replay(args, rust, process, port, secret, 'Rust')

        javis = root / 'javis'
        javis.mkdir()
        port, secret = port_for_run(), secrets.token_urlsafe(24)
        argv = ['node', '-e', JAVIS_HUB.replace('desktop-client-fixture', 'rust-desktop'),
                str(args.reference), str(port), str(javis / 'devices.json'), '350']
        with host(argv, javis, dict(os.environ, TOKEN_MONITOR_SECRET=secret)) as process:
            ready(port, secret, 350, 'Javis Hub', process)
            javis_replay = replay(args, javis, process, port, secret, 'Javis')
    assert rust_replay == javis_replay
    clock = subprocess.run(['node', '-e', REFERENCE_CLOCK, str(args.reference)],
                           check=True, capture_output=True, text=True, timeout=20)
    results = {
        'rust_hub': rust_replay, 'javis_node_hub': javis_replay,
        'reference_clock': json.loads(clock.stdout), 'windows_build': platform.version(),
        'app_exe_sha256': sha(args.exe), 'scanner_sha256': sha(args.scanner),
        'reference_hub_sha256': sha(args.reference / 'src/hub/server.js'),
        'reference_aggregation_sha256': sha(args.reference / 'src/shared/usage.js'),
    }
    args.output.write_text(json.dumps(results, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results, indent=2))


if __name__ == '__main__':
    main()
