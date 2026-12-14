"""Check Windows session publishing against the real Rust and pinned Javis Hubs."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timedelta
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import re
import secrets
import subprocess
import tempfile
import time
from threading import Thread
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
const {base, secret, device, revision, ranges, daily, periodRows} = JSON.parse(fs.readFileSync(0, 'utf8'));
const {fetchFixedRange} = require(path.join(process.argv[1], 'src/shared/fixedRangeClient.js'));
const {resolveSyncedSessionPeriod} = require(path.join(process.argv[1], 'src/electron/syncedFixedPeriod.js'));
(async () => {
  const headers = {authorization: 'Bearer ' + secret};
  for (const [name, dates, rows, tokens] of ranges) {
    const period = await fetchFixedRange(fetch, base, device, name, dates, headers, revision);
    assert.equal(period.totalTokens, tokens);
    assert.equal(Object.keys(period.sessions).length, rows);
  }
  const stats = await (await fetch(base + '/api/stats', {headers})).json();
  const producer = stats.devices.filter(row => row.deviceId === device);
  assert.equal(producer.length, 1);
  if (daily) {
    for (const [name, count, tokens] of periodRows) {
      assert.equal(producer[0].sessionDetailsOmitted[name], count);
      assert.ok(stats.sessionDetailsOmitted[name] >= count);
      const result = await resolveSyncedSessionPeriod(name, producer, stats.fixedRangeRevisions, {
        now: Date.now(),
        read: (id, range, dates, revision) => fetchFixedRange(fetch, base, id, range, dates, headers, revision)
      });
      assert.equal(result.detailsAvailable, true);
      assert.equal(result.period.totalTokens, tokens);
      assert.equal(Object.keys(result.period.sessions).length, count);
    }
  } else {
    assert.ok(!producer[0].sessionDetailsOmitted);
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
"""


@contextmanager
def negotiation_proxy(port, scenario=None, intercept=None):
    seen = {'daily_rejections': 0, 'legacy_acknowledgments': 0}
    if scenario is None and intercept is None:
        yield port, seen
        return

    class Proxy(BaseHTTPRequestHandler):
        def forward(self):
            size = int(self.headers.get('Content-Length', 0))
            body = self.rfile.read(size) if size else None
            if intercept is not None and body and (status := intercept(self.command, self.path, body)):
                self.send_response(status)
                self.send_header('Content-Type', 'application/json')
                self.end_headers()
                self.wfile.write(b'{"error":"fixture_intercept"}')
                return
            if (scenario == 'reject-daily' and self.command == 'PUT'
                    and self.path.startswith('/api/fixed-ranges?') and body):
                ranges = json.loads(body).get('ranges', {})
                if any(re.fullmatch(r'\d{4}-\d{2}-\d{2}', name) for name in ranges):
                    seen['daily_rejections'] += 1
                    self.send_response(413)
                    self.send_header('Content-Type', 'application/json')
                    self.end_headers()
                    self.wfile.write(b'{"error":"fixture_daily_limit"}')
                    return
            upstream = HTTPConnection('127.0.0.1', port, timeout=70)
            headers = {key: value for key, value in self.headers.items()
                       if key.lower() not in ('host', 'connection', 'content-length')}
            try:
                upstream.request(self.command, self.path, body, headers)
                response = upstream.getresponse()
                self.send_response(response.status)
                self.send_header('Content-Type', response.getheader('Content-Type', 'application/json'))
                if self.path.startswith('/api/stats/stream'):
                    self.end_headers()
                    while chunk := response.read1(16384):
                        self.wfile.write(chunk)
                        self.wfile.flush()
                    return
                payload = response.read()
                if scenario == 'legacy-ack' and self.path == '/api/ingest' and response.status == 200:
                    reply = json.loads(payload)
                    if reply.pop('dailySessionRanges', None) == 1:
                        seen['legacy_acknowledgments'] += 1
                    payload = json.dumps(reply).encode()
                self.send_header('Content-Length', str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
            except (ConnectionError, TimeoutError):
                pass
            finally:
                upstream.close()

        do_GET = do_POST = do_PUT = forward

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(('127.0.0.1', 0), Proxy) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_port, seen
        finally:
            server.shutdown()
            thread.join()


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
    oldest = str(uuid.uuid5(uuid.NAMESPACE_URL, 'token-monitor-range-sender/day30'))
    json_lines(path.with_name(oldest + '.jsonl'), [claude_turn(now - timedelta(days=30), oldest, 1)])
    return now.date(), path, active


def published(port, secret, device):
    return request(port, '/api/stats', secret).get('fixedRangeRevisions', {}).get(device)


def check_pages(port, secret, device, revision, expectations, day, daily):
    route = '/api/fixed-ranges?deviceId=' + device
    index = request(port, route, secret)
    assert index['revision'] == revision
    assert set(index['ranges']) == set(expectations)
    days = [(day - timedelta(days=offset)).isoformat() for offset in range(30, -1, -1)]
    date_index = request(port, route + '&daily=1', secret)
    assert date_index['revision'] == index['revision']
    assert date_index['observedAt'] == index['observedAt']
    if daily:
        assert list(date_index['ranges']) == days
        assert date_index['ranges'][days[-2]]['pageCount'] > 1
        assert date_index['ranges'][days[0]]['totals']['totalTokens'] == 210
        assert date_index['ranges'][days[0]]['sessions'] == 1
    else:
        assert date_index['ranges'] == index['ranges']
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


def replay(args, root, mode, scenario=None):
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

    def producer(process, sender_address):
        events = RenderEvents(process)
        _, marker, state = saved(process, events, 'save', name='Fixture Hub', address=sender_address, secret=secret)
        client_state(events, marker, 'connected', starting, state['active'])
        saved(process, events, 'share_usage', enabled=True)
        ready(port, secret, starting + 350, 'aggregate sharing', hub)
        device = json.loads(profile.read_text(encoding='utf-8'))['producer_id']
        assert published(port, secret, device) is None

        saved(process, events, 'share_sessions', enabled=True)
        revision = repeat_until(lambda: published(port, secret, device), 'named session revision', process, timeout=65)
        daily = not args.legacy and scenario is None
        if daily:
            def counts_ready():
                stats = request(port, '/api/stats', secret)
                return stats.get('sessionDetailsOmitted', {}).get('today') == 2
            repeat_until(counts_ready, 'published Today omissions', process, timeout=25)
        check_pages(port, secret, device, revision, expected, day, daily)
        month_count, month_tokens = 2, 350
        if day.day > 1:
            month_count += SIDE_SESSIONS
            month_tokens += yesterday
        if day.day == 31:
            month_count += 1
            month_tokens += 210
        payload = {'base': address, 'secret': secret, 'device': device, 'revision': revision,
                   'daily': daily, 'periodRows': [('today', 2, 350), ('month', month_count, month_tokens)],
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

    with host(argv, host_root, env) as hub, negotiation_proxy(port, scenario) as (sender_port, seen):
        ready(port, secret, starting, mode, hub)
        run_app(source_root, source_env, app, lambda process:
                producer(process, f'http://127.0.0.1:{sender_port}'), True)
    if scenario == 'legacy-ack':
        assert seen['legacy_acknowledgments'] > 0
    if scenario == 'reject-daily':
        assert seen['daily_rejections'] > 0
    return {'ranges': len(expected), 'last7_tokens': expected['last7'][2],
            'last7_sessions': expected['last7'][1], 'multi_page': True,
            'opaque_sessions': True, 'cross_midnight_session_tokens': [210, 420],
            'without_sessions_page': True, 'disabled_detail_kept_aggregate': True,
            'daily_days': 31 if not args.legacy and scenario is None else 0}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    parser.add_argument('--legacy', action='store_true', help='Expect a build that sends only named ranges')
    parser.add_argument('--negotiation', action='store_true', help='Replay legacy and rejected daily uploads')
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
        if args.negotiation:
            result['legacy_ack'] = replay(args, root / 'legacy', 'rust', 'legacy-ack')
            result['daily_rejected'] = replay(args, root / 'rejected', 'javis', 'reject-daily')
    result.update(windows_build=platform.version(), app_exe_sha256=sha(args.exe),
                  scanner_sha256=sha(args.scanner),
                  reference_hub_sha256=sha(args.reference / 'src/hub/server.js'))
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
