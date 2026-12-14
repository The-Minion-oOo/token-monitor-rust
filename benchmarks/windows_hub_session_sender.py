"""Check Windows session publishing against the real Rust and pinned Javis Hubs."""

import argparse
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
import platform
import re
import secrets
import subprocess
import tempfile
import time
import uuid
from urllib.error import HTTPError

from windows_activity import run_app
from windows_baseline import (RenderEvents, claude_turn, json_lines, port_for_run, repeat_until,
                              roots_and_settings, send_command, write_fixture)
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, request, sha, wait_state
from windows_hub_session_receiver import read, windows
from windows_saved_hubs import client_state, quit_client, saved


SIDE_SESSIONS = 540
NODE_READ = """
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {base, secret, device, revision, ranges} = JSON.parse(fs.readFileSync(0, 'utf8'));
const {fetchFixedRange} = require(path.join(process.argv[1], 'src/shared/fixedRangeClient.js'));
(async () => {
  for (const [name, dates, rows, tokens] of ranges) {
    const period = await fetchFixedRange(fetch, base, device, name, dates,
      {authorization: 'Bearer ' + secret}, revision);
    assert.equal(period.totalTokens, tokens);
    assert.equal(Object.keys(period.sessions).length, rows);
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
"""


def seed(root):
    _, path, active, base = write_fixture(root, 'small')
    assert base == 350
    now = datetime.now().astimezone()
    yesterday = now - timedelta(days=1)
    old, new = claude_turn(yesterday, active, 1), claude_turn(now, active, 2)
    old['message']['content'][0]['text'] = 'generated-private-preview-canary'
    json_lines(path, [old, new])
    for n in range(SIDE_SESSIONS):
        identity = str(uuid.uuid5(uuid.NAMESPACE_URL, f'token-monitor-range-sender/{n}'))
        target = path.with_name(identity + '.jsonl')
        json_lines(target, [claude_turn(yesterday, identity, 1)])
    return now.date(), path, active


def published(port, secret, device):
    return request(port, '/api/stats', secret).get('fixedRangeRevisions', {}).get(device)


def check_pages(port, secret, device, revision, expectations):
    route = '/api/fixed-ranges?deviceId=' + device
    index = request(port, route, secret)
    assert index['revision'] == revision
    assert set(index['ranges']) == set(expectations)
    assert index['ranges']['yesterday']['pageCount'] > 1
    shared_ids = {}
    for name, (dates, count, total) in expectations.items():
        entry = index['ranges'][name]
        assert (entry['start'], entry['end']) == tuple(day.isoformat() for day in dates)
        assert entry['sessions'] == count and entry['totals']['totalTokens'] == total
        combined = {}
        for page in range(entry['firstPage'], entry['firstPage'] + entry['pageCount']):
            data = request(port, f'{route}&revision={revision}&page={page}', secret)
            compact = json.dumps(data['rows'], ensure_ascii=False, separators=(',', ':')).encode()
            assert len(compact) <= 512 * 1024
            for row_range, kind, key, row in data['rows']:
                assert row_range == name and kind == 'sessions'
                assert re.fullmatch(r'(?:codex|claude):[0-9a-f]{64}', key), key
                assert key not in combined
                assert row['unpricedTokens'] == row['totalTokens']
                assert not any(row.get(field) for field in ('title', 'preview', 'message', 'projectLabel'))
                combined[key] = row['totalTokens']
        assert len(combined) == count
        if name in ('yesterday', 'last7'):
            shared_ids[name] = combined
    across = {key for key, total in shared_ids['last7'].items() if total == 420}
    assert len(across) == 1 and shared_ids['yesterday'][across.pop()] == 210


def replay(args, root, mode):
    host_root, source_root, reader_root = (root / name for name in ('hub', 'producer', 'reader'))
    _, source_env = roots_and_settings(source_root)
    _, reader_env = roots_and_settings(reader_root)
    day, log, active = seed(source_root)
    dated = windows(day)
    yesterday = (SIDE_SESSIONS + 1) * 210
    expected = {name: (bounds, SIDE_SESSIONS + 2, 350 + yesterday) for name, bounds in dated.items()}
    expected['yesterday'] = (dated['yesterday'], SIDE_SESSIONS + 1, yesterday)
    if day.weekday() == 0:
        expected['week'] = (dated['week'], 2, 350)

    port, secret = port_for_run(), secrets.token_urlsafe(24)
    address = f'http://127.0.0.1:{port}'
    starting = 0 if mode == 'rust' else 100
    if mode == 'rust':
        _, env = roots_and_settings(host_root)
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        argv = command(args.exe, args.scanner, port)
    else:
        host_root.mkdir(parents=True)
        env = dict(os.environ, TOKEN_MONITOR_SECRET=secret)
        argv = ['node', '-e', JAVIS_HUB, str(args.reference), str(port), str(host_root / 'devices.json'), '100']
    app = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
    profile = Path(source_env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-profiles.json'

    def producer(process):
        events = RenderEvents(process)
        _, marker, state = saved(process, events, 'save', name='Fixture Hub', address=address, secret=secret)
        client_state(events, marker, 'connected', starting, state['active'])
        saved(process, events, 'share_usage', enabled=True)
        ready(port, secret, starting + 350, 'aggregate sharing', hub)
        device = json.loads(profile.read_text(encoding='utf-8'))['producer_id']
        assert published(port, secret, device) is None

        saved(process, events, 'share_sessions', enabled=True)
        revision = repeat_until(lambda: published(port, secret, device), 'named session revision', process, timeout=65)
        check_pages(port, secret, device, revision, expected)
        payload = {'base': address, 'secret': secret, 'device': device, 'revision': revision,
                   'ranges': [[name, {'start': dates[0].isoformat(), 'end': dates[1].isoformat()}, count, total]
                              for name, (dates, count, total) in expected.items()]}
        subprocess.run(['node', '-e', NODE_READ, str(args.reference)], input=json.dumps(payload),
                       text=True, capture_output=True, check=True, timeout=40)

        def reader(receiver):
            reader_events = RenderEvents(receiver)
            mark = time.perf_counter()
            send_command(receiver, f'connect-hub {address} {secret}')
            wait_state(reader_events, mark, 'connected', starting + 350, 2)
            for name, (dates, count, total) in expected.items():
                read(receiver, reader_events, device, name, dates, count, total)
            quit_client(receiver)

        run_app(reader_root, reader_env, app, reader, True)
        saved(process, events, 'share_sessions', enabled=False)
        json_lines(log, [claude_turn(datetime.now().astimezone(), active, 3)], 'a')
        ready(port, secret, starting + 560, 'aggregate remained enabled', hub)
        try:
            request(port, '/api/fixed-ranges?deviceId=' + device, secret)
        except HTTPError as error:
            assert error.code == 404
        else:
            raise AssertionError('The newer observation still published session pages')
        quit_client(process)

    with host(argv, host_root, env) as hub:
        ready(port, secret, starting, mode, hub)
        run_app(source_root, source_env, app, producer, True)
    return {'ranges': len(expected), 'last7_tokens': expected['last7'][2],
            'last7_sessions': expected['last7'][1], 'multi_page': True,
            'opaque_sessions': True, 'cross_midnight_session_tokens': [210, 420],
            'without_sessions_page': True, 'disabled_detail_kept_aggregate': True}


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-session-sender-') as directory:
        root = Path(directory)
        result = {mode: replay(args, root / mode, mode) for mode in ('rust', 'javis')}
    assert result['rust'] == result['javis']
    result.update(windows_build=platform.version(), app_exe_sha256=sha(args.exe),
                  scanner_sha256=sha(args.scanner),
                  reference_hub_sha256=sha(args.reference / 'src/hub/server.js'))
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
