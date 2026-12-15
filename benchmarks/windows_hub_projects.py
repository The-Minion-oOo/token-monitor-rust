"""Verify shared project rows and paged reports on the Windows receiver."""

import argparse
from datetime import datetime, timezone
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
from windows_baseline import RenderEvents, port_for_run, roots_and_settings, send_command, write_fixture
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha, wait_state
from windows_multi_device_hub import call


REFERENCE_PROJECT = """
const path = require('node:path');
const { projectPageUpload } = require(path.join(process.argv[1], 'src/shared/projectPageClient.js'));
const input = JSON.parse(process.argv[2]);
console.log(JSON.stringify(projectPageUpload({allTime:{projects:input}})));
"""


def row(label, tokens, cost, clients=None):
    return {'label': label, 'tokens': tokens, 'costUsd': cost,
            'clients': clients if clients is not None else {'codex': tokens}}


def publication(ref, rows):
    result = subprocess.run(['node', '-e', REFERENCE_PROJECT, str(ref), json.dumps(rows)],
                            check=True, capture_output=True, text=True, timeout=15)
    return json.loads(result.stdout)


def reference_grouping(ref, sessions):
    script = """
const path = require('node:path');
const { projectRowsForPeriod } = require(path.join(process.argv[1], 'src/electron/renderer/projectRows.js'));
const input = JSON.parse(process.argv[2]);
const rows = projectRowsForPeriod({ sessions: input });
console.log(JSON.stringify(Object.fromEntries(rows.map(row => [
  row.key, [row.name, row.value, row.cost, row.unpricedTokens || 0]
]))));
"""
    result = subprocess.run(['node', '-e', script, str(ref), json.dumps(sessions)],
                            check=True, capture_output=True, text=True, encoding='utf-8', timeout=15)
    return json.loads(result.stdout)


def device(identifier, today, month, lifetime, projects=True):
    return {'deviceId': identifier, 'hostname': identifier,
            'updatedAt': datetime.now(timezone.utc).isoformat(),
            'projectsEnabled': projects, 'today': today, 'month': month, 'allTime': lifetime}


def with_pages(payload, revision, overlap=False):
    return {**payload, 'allTimeProjectsOmitted': True, 'allTimeProjectsRevision': revision,
            'allTimeProjectsIncomplete': overlap}


def upload(port, secret, payload):
    status, ack = call(port, secret, '/api/ingest', payload, 'POST', minimal=True)
    assert status == 200 and ack['ok']
    return ack


def call_page(port, secret, device_id, payload=None, params=''):
    return call(port, secret, '/api/all-time-projects?deviceId=' + device_id + params,
                payload, 'GET' if payload is None else 'PUT')


def page(revision, index, rows):
    return {'revision': revision, 'page': index, 'pageCount': 2, 'rows': rows}


def wait_projects(events, mark, period, expected, incomplete, unpriced=None):
    last = None
    deadline = time.perf_counter() + 35
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        stamp, event = item
        if stamp < mark or event['event'] != 'hubprojects' or event['range'] != period:
            continue
        if event['result'] is None:
            last = event
            continue
        report = event['result']
        actual = {key: [row['label'], row['tokens'], round(row['costUsd'], 7)]
                  for key, row in report['rows'].items()}
        last = actual, report['incomplete']
        if last == (expected, incomplete):
            verified = {'rows': actual, 'incomplete': incomplete}
            if unpriced is not None:
                missing = {key: row['unpricedTokens'] for key, row in report['rows'].items()
                           if row.get('unpricedTokens', 0) > 0}
                assert missing == unpriced, missing
                verified['unpricedTokens'] = missing
            return verified
    raise TimeoutError(f'Expected {period} projects {expected} with incomplete={incomplete}. Last result {last}')


def ready_projects(port, secret, expected):
    status, stats = call(port, secret, '/api/stats')
    assert status == 200
    assert stats.get('allTimeProjectRevisions', {}).get('project-b') == expected
    assert 'Private generated project text' not in json.dumps(stats)


def replay(args, client, events, port, secret, rust):
    a = device('project-a',
               {'totalTokens': 11, 'sessions': {
                   'codex:fixture': {'sessionId': 'fixture', 'client': 'codex', 'totalTokens': 10,
                                     'costUsd': .1, 'projectLabel': 'Atlas',
                                     'title': 'Private generated project text'},
                   'reasonix:fixture': {'client': 'reasonix', 'totalTokens': 1, 'projectLabel': 'Ignored'},
               }},
               {'totalTokens': 30, 'projects': {'atlas': row('Atlas', 30, .3)},
                'sessions': {'codex:duplicate': {'client': 'codex', 'totalTokens': 30, 'projectLabel': 'Atlas'}}},
               {'totalTokens': 100, 'projects': {'atlas': row('Atlas', 100, 1.0)}})
    b = device('project-b',
               {'totalTokens': 4, 'sessions': {'claude:fixture': {'sessionId': 'fixture', 'client': 'claude',
                                'totalTokens': 4, 'costUsd': .04, 'projectLabel': 'atlas'}}},
               {'totalTokens': 12, 'projects': {'atlas': row('atlas', 12, .12)}},
               {'totalTokens': 60, 'projects': {}})
    original = publication(args.reference, {'atlas': row('atlas', 40, 1e-7),
                                            'beta': row('Beta', 20, .20000000000000004)})
    changed = publication(args.reference, {'atlas': row('atlas', 55, .55), 'beta': row('Beta', 22, .22)})
    first = original['revision']
    next_revision = changed['revision']
    upload(port, secret, a)
    intro = upload(port, secret, with_pages(b, first))
    assert intro['allTimeProjectPages'] == 1 and intro['allTimeProjectsRevision'] is None
    assert call_page(port, secret, 'project-b')[0] == 404
    assert call_page(port, 'wrong-fixture-secret', 'project-b')[0] == 401
    ready_projects(port, secret, None)

    mark = time.perf_counter()
    send_command(client, f'connect-hub http://127.0.0.1:{port} {secret}')
    wait_state(events, mark, 'connected', 15, 3)

    def select(command, period, rows, incomplete):
        mark = time.perf_counter()
        send_command(client, command)
        return wait_projects(events, mark, period, rows, incomplete)

    totals = {
        'today': select('hub-projects-today', 'today', {'atlas': ['Atlas', 14, .14]}, False),
        'month': select('hub-projects-month', 'month', {'atlas': ['Atlas', 42, .42]}, False),
        'before_pages': select('hub-projects-all', 'allTime', {'atlas': ['Atlas', 100, 1]}, True),
    }

    status, result = call_page(port, secret, 'project-b', page(first, 0, original['rows'][:1]))
    assert status == 200 and result['complete'] is False
    assert call_page(port, secret, 'project-b')[0] == 404
    assert call_page(port, secret, 'project-b', page(first, 1, original['rows'][:1]))[0] == 400
    mark = time.perf_counter()
    status, result = call_page(port, secret, 'project-b', page(first, 1, original['rows'][1:]))
    assert status == 200 and result['complete'] is True
    totals['published'] = wait_projects(events, mark, 'allTime',
                                        {'atlas': ['Atlas', 140, 1.0000001], 'beta': ['Beta', 20, .2]}, False)
    status, index = call_page(port, secret, 'project-b')
    assert status == 200 and index == {'revision': first, 'pageCount': 2}
    ready_projects(port, secret, first)
    for index in range(2):
        status, result = call_page(port, secret, 'project-b', params=f'&page={index}&revision={first}')
        assert status == 200 and result['rows'] == original['rows'][index:index + 1]

    b['allTime']['totalTokens'] = 77
    upload(port, secret, with_pages(b, next_revision))
    assert call_page(port, secret, 'project-b')[0] == 404
    assert call_page(port, secret, 'project-b', {
        'revision': next_revision, 'page': 0, 'pageCount': 2,
        'baseRevision': 'f' * 64, 'changes': changed['rows'][:1],
    })[0] == 409

    mark = time.perf_counter()
    for index in range(2):
        status, result = call_page(port, secret, 'project-b', {
            'revision': next_revision, 'page': index, 'pageCount': 2,
            'baseRevision': first, 'changes': changed['rows'][index:index + 1],
        })
        assert status == 200 and result['complete'] is (index == 1)
    totals['replaced'] = wait_projects(events, mark, 'allTime',
                                       {'atlas': ['Atlas', 155, 1.55], 'beta': ['Beta', 22, .22]}, False)
    ready_projects(port, secret, next_revision)
    assert call_page(port, secret, 'project-b', params=f'&page=0&revision={first}')[0] == 409
    status, result = call_page(port, secret, 'project-b', page(next_revision, 0, changed['rows'][:1]))
    assert status == 200 and result['complete'] is True

    # A complete page set can exist beside an explicitly overlapping inline report.
    # The Windows client uses the inline fallback by itself in that case.
    mark = time.perf_counter()
    overlapping = {**b, 'allTime': {'totalTokens': 77, 'projects': {'atlas': row('atlas', 30, .30)}}}
    upload(port, secret, with_pages(overlapping, next_revision, overlap=True))
    totals['overlap'] = wait_projects(events, mark, 'allTime', {'atlas': ['Atlas', 130, 1.3]}, True)

    mark = time.perf_counter()
    upload(port, secret, {**b, 'projectsEnabled': False})
    assert call_page(port, secret, 'project-b')[0] == 404
    totals['disabled'] = wait_projects(events, mark, 'allTime', {'atlas': ['Atlas', 100, 1]}, True)
    mark = time.perf_counter()
    assert call(port, secret, '/api/devices/project-b', method='DELETE')[0] == 200
    assert call_page(port, secret, 'project-b')[0] == 404
    totals['removed'] = wait_projects(events, mark, 'allTime', {'atlas': ['Atlas', 100, 1]}, False)
    first_unicode = {'sessionId': 'unicode', 'client': 'codex', 'projectLabel': ' Café ', 'totalTokens': 80,
                     'costUsd': .25, 'unpricedTokens': 40}
    second_unicode = {'sessionId': 'unicode', 'client': 'claude', 'projectLabel': 'café', 'totalTokens': 20, 'costUsd': .15}
    reference_rows = reference_grouping(args.reference, {'codex:unicode': first_unicode,
                                                          'claude:unicode': second_unicode})
    assert reference_rows == {'café': ['Café', 100, .4, 40]}, reference_rows
    for payload, session, usage in [(a, 'codex:unicode', first_unicode),
                                      (b, 'claude:unicode', second_unicode)]:
        today = payload['today']
        today['totalTokens'] += usage['totalTokens']
        today['sessions'][session] = usage
        payload['updatedAt'] = datetime.now(timezone.utc).isoformat()
        upload(port, secret, payload)
    mark = time.perf_counter()
    send_command(client, 'hub-projects-today')
    totals['unicode_today'] = wait_projects(
        events, mark, 'today', {'atlas': ['Atlas', 14, .14], 'café': reference_rows['café'][:3]},
        False, unpriced={'café': 40})
    if rust:
        status, response = call(port, secret, '/api/devices')
        assert status == 200
        local = next(device for device in response['devices'] if device['deviceId'] == 'rust-desktop')
        assert local['projectsEnabled'] is False and 'projects' not in local['periods']['today']
        assert 'Private generated project text' not in json.dumps(response)
    return totals


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    for field in ('exe', 'scanner', 'reference'):
        setattr(args, field, getattr(args, field).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix='token-monitor-project-hub-') as directory:
        root = Path(directory)
        rust_root = root / 'rust'
        javis_root = root / 'javis'
        javis_root.mkdir()
        _, rust_env = roots_and_settings(rust_root)
        rust_port, javis_port = port_for_run(), port_for_run()
        rust_secret, javis_secret = secrets.token_urlsafe(24), secrets.token_urlsafe(24)
        rust_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = rust_secret
        javis_env = dict(os.environ, TOKEN_MONITOR_SECRET=javis_secret)
        argv = ['node', '-e', JAVIS_HUB, str(args.reference), str(javis_port),
                str(javis_root / 'devices.json'), '0']
        client_root = root / 'client'
        _, client_env = roots_and_settings(client_root)
        with (host(command(args.exe, args.scanner, rust_port), rust_root, rust_env) as rust,
              host(argv, javis_root, javis_env) as javis):
            ready(rust_port, rust_secret, 0, 'Rust local Today', rust)
            ready(javis_port, javis_secret, 0, 'Javis local Today', javis)

            def collect(client):
                events = RenderEvents(client)
                rust_result = replay(args, client, events, rust_port, rust_secret, True)
                javis_result = replay(args, client, events, javis_port, javis_secret, False)
                assert rust_result == javis_result
                write_fixture(rust_root, 'small')
                ready(rust_port, rust_secret, 465, 'Rust and generated device Today total', rust)
                status, device_list = call(rust_port, rust_secret, '/api/devices')
                assert status == 200
                local = next(device for device in device_list['devices'] if device['deviceId'] == 'rust-desktop')
                assert local['periods']['today']['totalTokens'] == 350
                assert 'projects' not in local['periods']['today']
                assert 'synthetic-project' not in json.dumps(device_list)
                send_command(client, 'quit')
                assert client.wait(timeout=15) == 0
                return {'rust_hub': rust_result, 'javis_node_hub': javis_result,
                        'private_local_project_fixture_tokens': 350}

            results = run_app(client_root, client_env,
                              [str(args.exe), '--benchmark', '--scanner', str(args.scanner)], collect, True)
    results.update(
        windows_build=platform.version(),
        app_exe_sha256=sha(args.exe), scanner_sha256=sha(args.scanner),
        reference_hub_sha256=sha(args.reference / 'src/hub/server.js'),
        reference_project_client_sha256=sha(args.reference / 'src/shared/projectPageClient.js'),
        reference_project_renderer_sha256=sha(args.reference / 'src/electron/renderer/projectRows.js'),
    )
    args.output.write_text(json.dumps(results, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results, indent=2))


if __name__ == '__main__':
    main()
