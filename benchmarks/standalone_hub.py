"""Exercise the standalone Hub with generated usage and an isolated state directory."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from http.client import HTTPConnection, IncompleteRead
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import tempfile
import time
import uuid


HOST = '127.0.0.1'
DEVICE = 'standalone-fixture'
STATE_ROUTE = '/api/sync/settings/modelAliases'
VALUE = {'modelAliases': {'gpt-5.4': 'Generated model'}, 'modelAliasGrouping': 'duplicates'}


def request(port, path, secret=None, method='GET', payload=None, duplicate=False, *,
            headers=None, expect_json=True):
    headers = dict(headers or {})
    if secret:
        headers['Authorization'] = 'Bearer ' + secret
    if payload is not None:
        headers['Content-Type'] = 'application/json'
    connection = HTTPConnection(HOST, port, timeout=5)
    try:
        if duplicate:
            connection.putrequest(method, path)
            connection.putheader('Authorization', headers['Authorization'])
            connection.putheader('Authorization', 'Bearer generated-other-secret')
            connection.endheaders()
        else:
            body = json.dumps(payload).encode() if payload is not None else None
            connection.request(method, path, body=body, headers=headers)
        response = connection.getresponse()
        return response.status, json.load(response) if expect_json else response.read()
    finally:
        connection.close()


@contextmanager
def stream(port, secret, v4=False):
    connection = HTTPConnection(HOST, port, timeout=5)
    headers = {'Authorization': 'Bearer ' + secret}
    if v4:
        headers['X-Token-Monitor-Stream'] = '4'
    try:
        connection.request('GET', '/api/stats/stream', headers=headers)
        with connection.getresponse() as response:
            assert response.status == 200
            assert response.getheader('Content-Type').startswith('text/event-stream')
            yield response
    finally:
        connection.close()


def event(response):
    kind, data = None, []
    while line := response.readline():
        line = line.rstrip(b'\r\n')
        if line.startswith(b'event:'):
            kind = line[6:].strip().decode()
        if line.startswith(b'data:'):
            data.append(line[5:].lstrip())
        if not line and data:
            return kind, json.loads(b'\n'.join(data))
    raise AssertionError('The Hub closed a live stream before the next update')


def available_port():
    with socket.socket() as probe:
        probe.bind((HOST, 0))
        return probe.getsockname()[1]


@contextmanager
def service(exe, state, secret, port=None, expected_devices=0):
    port = port if port is not None else available_port()
    env = dict(os.environ, TOKEN_MONITOR_RUST_HUB_SECRET=secret)
    argv = [str(exe), '--bind', f'{HOST}:{port}', '--state-dir', str(state), '--session-titles']
    flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == 'nt' else 0
    with subprocess.Popen(argv, env=env, creationflags=flags, stdout=subprocess.DEVNULL,
                          stderr=subprocess.PIPE) as process:
        try:
            deadline = time.monotonic() + 15
            while True:
                if process.poll() is not None:
                    raise RuntimeError(process.stderr.read().decode(errors='replace'))
                try:
                    status, health = request(port, '/api/health')
                except ConnectionError:
                    if time.monotonic() >= deadline:
                        raise
                    time.sleep(.05)
                    continue
                assert status == 200 and health['deviceCount'] == expected_devices
                assert health['deployment'] == 'standalone' and health['secretRequired']
                break
            yield process, port, argv, env
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=5)


def stop(process, active_stream):
    process.send_signal(signal.CTRL_BREAK_EVENT if os.name == 'nt' else signal.SIGTERM)
    assert process.wait(timeout=8) == 0
    try:
        assert active_stream.readline() == b''
    except IncompleteRead as error:
        assert not error.partial
    except ConnectionError:
        pass


def publish_range(port, secret, payload):
    now = datetime.now(timezone.utc)
    day = now.date()
    start = (day - timedelta(days=6)).isoformat()
    end = day.isoformat()
    end_at = (now.replace(hour=0, minute=0, second=0, microsecond=0) + timedelta(days=1)).isoformat()
    payload['updatedAt'] = now.isoformat()
    payload['periodWindows'] = {'timeZone': 'UTC', 'today': {'key': end, 'endsAt': end_at}}
    payload['history'] = {'daily': [{'date': end, 'tokens': 350, 'cost': 0}]}
    assert request(port, '/api/ingest', secret, 'POST', payload)[0] == 200
    revision = str(uuid.uuid4())
    route = f"/api/fixed-ranges?deviceId={payload['deviceId']}"
    assert request(port, route, secret, 'PUT', {
        'observedAt': payload['updatedAt'], 'revision': revision, 'page': 0, 'totalPages': 1,
        'ranges': {'last7': {'start': start, 'end': end, 'totals': {'totalTokens': 350},
                             'sessions': 1, 'projects': 0, 'firstPage': 0, 'pageCount': 1}},
        'rows': [['last7', 'sessions', 'codex:fixture',
                  {'client': 'codex', 'sessionId': 'fixture', 'totalTokens': 350}]],
    }) == (200, {'complete': True})
    status, index = request(port, route, secret)
    assert status == 200 and index['revision'] == revision
    return route, index


def test(exe, directory):
    secret = secrets.token_urlsafe(24)
    realm = dict(os.environ, TOKEN_MONITOR_RUST_HUB_SECRET='')
    missing = subprocess.run([str(exe)], env=realm, capture_output=True, timeout=5, check=False)
    assert missing.returncode != 0 and b'TOKEN_MONITOR_RUST_HUB_SECRET' in missing.stderr
    realm['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    wildcard = subprocess.run([str(exe), '--bind', '0.0.0.0:0'], env=realm,
                              capture_output=True, timeout=5, check=False)
    assert wildcard.returncode != 0 and b'private LAN address' in wildcard.stderr
    owner = str(uuid.uuid4())
    policy = f'/api/sync/titles/{DEVICE}-titles'
    with service(exe, directory, secret) as (process, port, argv, env):
        for credential in (None, 'generated-wrong-secret'):
            assert request(port, '/api/stats', credential)[0] == 401
        assert request(port, '/api/stats', secret, duplicate=True)[0] == 401
        assert request(port, '/api/stats', secret)[1]['devices'] == []
        conflicting = argv.copy()
        conflicting[2] = f'{HOST}:0'
        collision = subprocess.run(conflicting, env=env, capture_output=True, timeout=5, check=False)
        assert collision.returncode != 0 and b'lock the state directory' in collision.stderr

        with stream(port, secret) as legacy, stream(port, secret, v4=True) as modern:
            for connection in (legacy, modern):
                kind, frame = event(connection)
                assert kind == 'snapshot' and frame['stats']['devices'] == []
            assert frame['revision'] > 0
            first_revision = frame['revision']
            payload = {'deviceId': DEVICE, 'name': 'Generated workstation',
                       'updatedAt': datetime.now(timezone.utc).isoformat(),
                       'today': {'totalTokens': 350, 'clients': {'codex': 350}}}
            assert request(port, '/api/ingest', secret, 'POST', payload)[0] == 200
            current = request(port, '/api/stats', secret)[1]
            assert current['periods']['today']['totalTokens'] == 350
            assert [device['deviceId'] for device in current['devices']] == [DEVICE]
            kind, update = event(legacy)
            assert kind == 'stats' and update['stats'] == current
            kind, update = event(modern)
            assert update['revision'] > first_revision
            if kind == 'delta':
                assert update['baseRevision'] == first_revision and update['patch']
            else:
                assert kind == 'stats' and update['stats'] == current

            assert request(port, f'/api/devices/{DEVICE}', secret, 'DELETE')[0] == 200
            assert event(legacy)[1]['stats']['devices'] == []
            assert request(port, '/api/stats', secret)[1]['devices'] == []
        status, settings = request(port, STATE_ROUTE, secret, 'PUT', {'baseRevision': 0, 'value': VALUE})
        assert status == 200 and settings['revision'] == 1 and settings['value'] == VALUE
        status, permit = request(port, policy, secret, 'PUT', {'enabled': True, 'owner': owner, 'claim': True})
        assert status == 200 and permit['generation'] == 1
        route, index = publish_range(port, secret, payload)
        correction = dict(payload, history=None)
        assert request(port, '/api/ingest', secret, 'POST', correction)[0] == 200
        assert request(port, '/api/stats', secret)[1]['devices'][0]['historyAvailable'] is False
        plain = dict(payload, deviceId='fixture-without-ranges')
        assert request(port, '/api/ingest', secret, 'POST', plain)[0] == 200
        with stream(port, secret) as active:
            assert len(event(active)[1]['stats']['devices']) == 2
            stop(process, active)

    with service(exe, directory, secret, expected_devices=2) as (process, port, _, _):
        assert request(port, route, secret) == (200, index)
        status, page = request(port, route + f"&revision={index['revision']}&page=0", secret)
        assert status == 200 and page['rows'][0][3]['totalTokens'] == 350
        # The Hub keeps the last report of every device, also of one without ranges.
        devices = {device['deviceId']: device for device in request(port, '/api/stats', secret)[1]['devices']}
        assert set(devices) == {DEVICE, plain['deviceId']}
        assert all(device['periods']['today']['totalTokens'] == 350 for device in devices.values())
        assert devices[DEVICE]['historyAvailable'] is False
        assert request(port, STATE_ROUTE, secret)[1] == settings
        assert request(port, policy, secret, 'PUT', {'enabled': True, 'owner': owner})[1] == permit
        with stream(port, secret, v4=True) as active:
            assert event(active)[1]['stats']['fixedRangeRevisions'] == {DEVICE: index['revision']}
            stop(process, active)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-standalone-') as temp:
        test(args.exe.resolve(strict=True), Path(temp))
    print('Standalone Hub smoke passed.')


if __name__ == '__main__':
    main()
