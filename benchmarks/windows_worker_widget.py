"""Replay the documented Widgy and Scriptable reads against the local Worker."""

import argparse
from http.client import HTTPConnection
import json
from math import isclose, isfinite
from pathlib import Path
import secrets
import tempfile
from urllib.parse import urlencode

from standalone_hub import HOST, request, service
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import sha
from windows_worker_hub import check_health, publish_agent, worker


STATS = '/api/stats'
PERIODS = ('today', 'month', 'allTime')
PEER = 'generated-widget-peer'
PEER_PERIODS = {'today': (1250, 0.125), 'month': (3450, 0.5), 'allTime': (9650, 1.25)}


def numbers(body):
    result = {}
    for name in PERIODS:
        entry = body['periods'][name]
        tokens, cost = entry['totalTokens'], entry['costUsd']
        assert type(tokens) is int and tokens >= 0
        assert type(cost) in (int, float) and isfinite(cost) and cost >= 0
        result[name] = {'tokens': tokens, 'cost_usd': cost}
    return result


def query_stats(secret):
    return STATS + '?' + urlencode({'secret': secret})


def check_cors(port, secret):
    headers = {'Origin': 'https://widget.example'}
    connection = HTTPConnection(HOST, port, timeout=5)
    try:
        connection.request('OPTIONS', STATS, headers={
            **headers,
            'Access-Control-Request-Method': 'GET',
            'Access-Control-Request-Headers': 'authorization',
        })
        response = connection.getresponse()
        assert response.status == 204 and not response.read()
        assert response.getheader('Access-Control-Allow-Origin') == '*'
        methods = response.getheader('Access-Control-Allow-Methods', '').split(',')
        allowed_headers = response.getheader('Access-Control-Allow-Headers', '').split(',')
        assert 'GET' in {method.strip().upper() for method in methods}
        assert 'authorization' in {header.strip().lower() for header in allowed_headers}
        connection.request('GET', query_stats(secret), headers=headers)
        response = connection.getresponse()
        assert response.status == 200
        assert response.getheader('Access-Control-Allow-Origin') == '*'
        assert response.getheader('Content-Type').startswith('application/json')
        assert response.getheader('Cache-Control') == 'no-store'
        return numbers(json.load(response))
    finally:
        connection.close()


def bearer_stats(port, secret):
    status, body = request(port, STATS, secret)
    assert status == 200
    return numbers(body)


def widget_stats(port, secret):
    status, payload = request(port, query_stats(secret))
    assert status == 200
    stats = numbers(payload)
    assert stats == bearer_stats(port, secret)
    return stats


def replay(args, runtime, secret, root):
    port = runtime.port
    build = check_health(runtime, secret)
    assert request(port, query_stats('generated-wrong-secret'))[0] == 401
    assert request(port, query_stats(secret), 'generated-wrong-secret')[0] == 401
    assert request(port, query_stats(secret), headers={'X-Token-Monitor-Secret': 'generated-wrong-secret'})[0] == 401
    assert request(port, query_stats('generated-wrong-secret'), secret)[0] == 200
    publish_agent(args, root / 'agent', port, secret)
    baseline = widget_stats(port, secret)
    assert all(period['tokens'] == 350 for period in baseline.values())
    assert check_cors(port, secret) == baseline

    periods = {name: {'totalTokens': tokens, 'costUsd': cost}
               for name, (tokens, cost) in PEER_PERIODS.items()}
    peer = {'deviceId': PEER, **periods}
    assert request(port, '/api/ingest', secret, 'POST', peer)[0] == 200
    combined = widget_stats(port, secret)
    for name, (tokens, cost) in PEER_PERIODS.items():
        assert combined[name]['tokens'] == baseline[name]['tokens'] + tokens
        assert isclose(combined[name]['cost_usd'], baseline[name]['cost_usd'] + cost,
                       rel_tol=0, abs_tol=1e-10)

    runtime.restart()
    assert widget_stats(port, secret) == combined
    assert request(port, '/api/devices/' + PEER, secret, 'DELETE')[0] == 200
    assert widget_stats(port, secret) == baseline
    assert request(port, '/api/public/stats')[0] == 404
    return {'build': build, 'rust_agent': baseline, 'with_priced_peer': combined,
            'retained_on_restart': True, 'restored_after_removal': True, 'public_stats_disabled': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('worker', 'agent', 'hub', 'scanner', 'output'):
        parser.add_argument(f'--{name}', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    for name in ('worker', 'agent', 'hub', 'scanner'):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256
    with tempfile.TemporaryDirectory(prefix='token-monitor-widget-') as folder:
        root = Path(folder)
        secret = secrets.token_urlsafe(24)
        with worker(args.worker, root / 'unconfigured-worker', '') as runtime:
            assert request(runtime.port, query_stats(secret))[0] == 503
        with worker(args.worker, root / 'worker', secret) as runtime:
            result = replay(args, runtime, secret, root)
        secret = secrets.token_urlsafe(24)
        with service(args.hub, root / 'standalone', secret) as (_, port, _, _):
            publish_agent(args, root / 'standalone-agent', port, secret)
            assert bearer_stats(port, secret) == result['rust_agent']
            assert request(port, query_stats(secret))[0] == 401
            assert request(port, '/api/public/stats', expect_json=False)[0] == 404
    result.update(standalone_bearer_verified=True,
                  agent_sha256=sha(args.agent), hub_sha256=sha(args.hub), scanner_sha256=sha(args.scanner),
                  worker_source_sha256=sha(args.worker / 'src/index.js'))
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
