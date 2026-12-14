"""Verify Windows and Node producers against the pinned Worker running locally."""

import argparse
from contextlib import contextmanager, suppress
from datetime import datetime
import json
import os
from pathlib import Path
from queue import Queue
import secrets
import subprocess
import tempfile
from threading import Thread
import time

import psutil

from standalone_hub import request
from windows_activity import run_app
from windows_baseline import RenderEvents, SYSTEM_ENV, repeat_until, roots_and_settings, write_fixture
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import sha
from windows_node_interop import compact
from windows_saved_hubs import after_event, client_state, quit_client, saved


UPLOAD_HEADERS = {'x-token-monitor-upload': '1', 'x-token-monitor-response': 'minimal'}


def kill_tree(process):
    with suppress(psutil.NoSuchProcess):
        for child in reversed(psutil.Process(process.pid).children(recursive=True)):
            with suppress(psutil.NoSuchProcess):
                child.kill()
    process.kill()


class LocalWorker:
    def __init__(self, process):
        self.process = process
        self.events = Queue()
        Thread(target=self.read, daemon=True).start()
        self.port = self.ready()

    def read(self):
        for line in self.process.stdout:
            if line.startswith('{'):
                self.events.put(json.loads(line))
        self.events.put(None)

    def ready(self):
        frame = self.events.get(timeout=45)
        assert frame is not None and frame['event'] == 'ready', frame
        return frame['port']

    def send(self, command):
        self.process.stdin.write(command + '\n')
        self.process.stdin.flush()

    def restart(self):
        self.send('restart')
        assert self.ready() == self.port


@contextmanager
def worker(source, directory, secret):
    directory.mkdir(parents=True)
    runner = Path(__file__).with_name('worker_hub_runtime.cjs')
    env = {key: value for key, value in os.environ.items()
           if key.upper() in SYSTEM_ENV | {'TEMP', 'TMP', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA'}}
    env['TOKEN_MONITOR_FIXTURE_SECRET'] = secret
    with (directory / 'runtime.log').open('w', encoding='utf-8') as logs, subprocess.Popen(
            ['node', str(runner), str(source), str(directory / 'state')],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=logs,
            text=True, encoding='utf-8', env=env) as process:
        try:
            runtime = LocalWorker(process)
            yield runtime
            runtime.send('quit')
            process.stdin.close()
            assert process.wait(timeout=20) == 0
        except BaseException as error:
            if not process.stdin.closed:
                with suppress(OSError):
                    process.stdin.close()
            if process.poll() is None:
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    kill_tree(process)
            detail = (directory / 'runtime.log').read_text(encoding='utf-8').strip()
            if detail:
                error.add_note(detail[-3000:])
            raise


def check_health(runtime, secret):
    status, health = request(runtime.port, '/api/health')
    assert status == 200 and health['runtime'] == 'cloudflare-worker'
    assert health['hubBuild']['coreRevision'] == 156 and health['hubBuild']['runtimeRevision'] == 22
    assert health['hubBuild']['coreBuildId'] == 'sha256:b7ed9096423c58baa9f9aa95525349753094ad8459792c968f08d5deaa93960e'
    assert health['hubBuild']['runtimeBuildId'] == 'sha256:8539a6783af29bfb74e0ca8d550242e48cc55f29ebbce3670fa80d236fb7caaf'
    assert request(runtime.port, '/api/public/stats')[0] == 404
    expected = 401 if secret else 503
    assert request(runtime.port, '/api/stats')[0] == expected
    assert request(runtime.port, '/api/stats', 'generated-wrong-secret')[0] == expected
    return health['hubBuild']


def publish_agent(args, root, port, secret):
    _, env = roots_and_settings(root)
    assert write_fixture(root, 'small')[3] == 350
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    command = [str(args.agent), '--hub', f'http://127.0.0.1:{port}', '--scanner', str(args.scanner),
               '--state-dir', str(root / 'state'), '--once']
    with subprocess.Popen(command, env=env, stdout=subprocess.DEVNULL,
                          stderr=subprocess.PIPE, text=True) as publisher:
        try:
            _, errors = publisher.communicate(timeout=65)
        except subprocess.TimeoutExpired:
            kill_tree(publisher)
            raise
        assert publisher.returncode == 0, errors.strip()


def windows(args, runtime, root, secret):
    desktop = root / 'desktop'
    _, desktop_env = roots_and_settings(desktop)
    assert write_fixture(desktop, 'small')[3] == 350
    port = runtime.port
    url = f'http://127.0.0.1:{port}'
    profile = Path(desktop_env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-profiles.json'

    def with_auth(route):
        status, body = request(port, route, secret)
        assert status == 200, (route, status)
        return body

    def run(process):
        events = RenderEvents(process)
        _, marker, connected = saved(process, events, 'save', name='Local Worker fixture',
                                     address=url, secret=secret)
        saved_id = connected['active']
        initial = with_auth('/api/stats').get('periods', {}).get('today', {}).get('totalTokens')
        client_state(events, marker, 'connected', initial, saved_id)
        saved(process, events, 'share_usage', enabled=True)
        saved(process, events, 'share_sessions', enabled=True)
        device = json.loads(profile.read_text(encoding='utf-8'))['producer_id']
        route = f'/api/fixed-ranges?deviceId={device}'
        today = datetime.now().astimezone().date().isoformat()

        def daily():
            code, body = request(port, route + '&daily=1', secret)
            return body if code == 200 and len(body['ranges']) == 31 and today in body['ranges'] else None

        def pages(index):
            revision = index['revision']
            return [with_auth(f'{route}&daily=1&revision={revision}&page={page}')['rows']
                    for page in range(index['pageCount'])]

        index = repeat_until(daily, 'daily Windows pages on the Worker', process, timeout=70)
        assert index['ranges'][today]['totals']['totalTokens'] == 350
        details = pages(index)
        sessions = [row for rows in details for day, kind, _, row in rows
                    if day == today and kind == 'sessions']
        assert sorted((row['client'], row['totalTokens']) for row in sessions) == [
            ('claude', 210), ('codex', 140)]
        assert set(with_auth(route)['ranges']) == {'yesterday', 'week', 'last7', 'last30'}
        mark = time.perf_counter()
        publish_agent(args, root / 'agent', port, secret)
        client_state(events, mark, 'connected', 700, saved_id)

        # Stop the Windows sender so a new publication cannot hide lost stored pages.
        saved(process, events, 'share_usage', enabled=False)
        peer = 'generated-worker-restart-peer'
        status, ack = request(port, '/api/ingest', secret, 'POST',
                              {'deviceId': peer, 'today': {'totalTokens': 0}}, headers=UPLOAD_HEADERS)
        assert status == 200 and ack['upload']['revision']
        revision = ack['upload']['revision']
        mark = time.perf_counter()
        runtime.restart()
        after_event(events, mark, 'hubclient', {'status': 'reconnecting'}, saved_id)
        client_state(events, mark, 'connected', 700, saved_id)
        persisted = with_auth(route + '&daily=1')
        assert persisted == index and pages(persisted) == details

        rejected, lost = request(port, '/api/ingest/delta', secret, 'POST',
                                 {'deviceId': peer, 'baseRevision': revision, 'patch': []},
                                 headers=UPLOAD_HEADERS)
        assert rejected == 409 and lost['error'] == 'upload_baseline_mismatch'
        mark = time.perf_counter()
        full = {'deviceId': peer, 'today': {'totalTokens': 100, 'clients': {'codex': 100}}}
        assert request(port, '/api/ingest', secret, 'POST', full, headers=UPLOAD_HEADERS)[0] == 200
        client_state(events, mark, 'connected', 800, saved_id)
        mark = time.perf_counter()
        assert request(port, '/api/devices/' + peer, secret, 'DELETE')[0] == 200
        client_state(events, mark, 'connected', 700, saved_id)
        quit_client(process)
        return {'daily_dates': 31, 'today_windows': 350, 'today_with_agent': 700,
                'today_after_full_retry': 800, 'today_after_removal': 700,
                'stored_pages': len(details), 'stored_pages_survived': True, 'old_baseline_status': rejected}

    return run_app(desktop, desktop_env, [str(args.desktop), '--benchmark', '--scanner', str(args.scanner)], run, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('worker', 'reference', 'desktop', 'agent', 'scanner', 'output'):
        parser.add_argument(f'--{name}', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    for name in ('worker', 'reference', 'desktop', 'agent', 'scanner'):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256
    with tempfile.TemporaryDirectory(prefix='token-monitor-worker-') as folder:
        root = Path(folder)
        secret = secrets.token_urlsafe(24)
        with worker(args.worker, root / 'no-secret', '') as runtime:
            build = check_health(runtime, '')
        with worker(args.worker, root / 'node', secret) as runtime:
            assert check_health(runtime, secret) == build
            recovery = compact(runtime.port, secret, args.reference)
            source = Path(__file__).with_name('hub_daily_ranges_reference.cjs')
            result = subprocess.run(['node', str(source), str(args.reference), 'worker'],
                                    input=json.dumps({'base': f'http://127.0.0.1:{runtime.port}', 'secret': secret}),
                                    capture_output=True, encoding='utf-8', timeout=65)
            assert result.returncode == 0, result.stderr.strip()
            daily = json.loads(result.stdout)
        with worker(args.worker, root / 'windows', secret) as runtime:
            live = windows(args, runtime, root / 'apps', secret)
    result = {'worker_build': build, 'compact': recovery, 'daily_and_titles': daily, 'windows_and_agent': live,
              'app_exe_sha256': sha(args.desktop), 'agent_exe_sha256': sha(args.agent),
              'scanner_sha256': sha(args.scanner), 'worker_source_sha256': sha(args.worker / 'src/index.js')}
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
