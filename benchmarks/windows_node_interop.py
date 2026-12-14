"""Check compact recovery and the packaged Windows desktop against the Rust Hub."""

import argparse
from datetime import datetime, time as midnight, timedelta
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

from standalone_hub import service, request
from windows_activity import run_app
from windows_baseline import claude_turn, json_lines, repeat_until, roots_and_settings, write_fixture
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, host, port_for_run, ready, sha


def compact(port, secret, reference):
    command = ['node', str(Path(__file__).with_name('hub_compact_reference.cjs')), str(reference)]
    day = datetime.now().astimezone().date()
    next_month = (day.replace(day=1) + timedelta(days=32)).replace(day=1)
    fixture = {'base': f'http://127.0.0.1:{port}', 'secret': secret,
               'day': day.isoformat(),
               'todayEndsAt': datetime.combine(day + timedelta(days=1), midnight()).astimezone().isoformat(),
               'monthEndsAt': datetime.combine(next_month, midnight()).astimezone().isoformat()}
    result = subprocess.run(command, input=json.dumps(fixture), capture_output=True, text=True, timeout=90)
    if result.returncode != 0:
        raise AssertionError(result.stderr.strip())
    return json.loads(result.stdout)


def packaged(args, port, secret, folder):
    profile, env = roots_and_settings(folder)
    _, claude, session, initial = write_fixture(folder, 'small')
    assert initial == 350
    local = profile / 'settings.json'
    export = folder / 'export'
    export.mkdir()
    settings = json.loads(local.read_text(encoding='utf-8'))
    settings.update(hubMode='client', hubUrl=f'http://127.0.0.1:{port}', secret=secret,
                    deviceId='generated-electron', exportAutoEnabled=True, exportDir=str(export),
                    exportIntervalMs=1000, syncUploadIntervalMs=0)
    local.write_text(json.dumps(settings), encoding='utf-8')
    payload = export / 'token-monitor-export.json'

    def run(process):
        def totals(expected):
            stats = request(port, '/api/stats', secret)[1]
            if stats['periods'].get('today', {}).get('totalTokens') != expected:
                return None
            try:
                exported = json.loads(payload.read_text(encoding='utf-8'))
            except (FileNotFoundError, PermissionError, json.JSONDecodeError):
                return None
            return expected if exported['snapshot']['today']['totalTokens'] == expected else None

        first = repeat_until(lambda: totals(350), 'Electron first upload and export', process, timeout=80)
        time.sleep(1.1)
        status, _ = request(port, '/api/ingest', secret, 'POST', {
            'deviceId': 'generated-peer', 'today': {'totalTokens': 100, 'clients': {'codex': 100}},
            'updatedAt': datetime.now().astimezone().isoformat(timespec='milliseconds'),
        })
        assert status == 200
        peer = repeat_until(lambda: totals(450), 'Electron peer update in export', process, timeout=60)
        time.sleep(1.1)
        json_lines(claude, [claude_turn(datetime.now().astimezone(), session, 2)], 'a')
        edited = repeat_until(lambda: totals(660), 'Electron local edit and export', process, timeout=80)
        stats = request(port, '/api/stats', secret)[1]
        assert {row['deviceId'] for row in stats['devices']} == {'generated-peer', 'generated-electron'}
        return {'hub_and_export_totals': [first, peer, edited], 'devices': 2}

    return run_app(folder, env, [str(args.electron), f'--user-data-dir={profile}', '--no-first-run'], run, False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('hub', 'reference', 'scanner', 'output'):
        parser.add_argument(f'--{name}', type=Path, required=True)
    parser.add_argument('--electron', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    for name in ('hub', 'reference', 'scanner'):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256

    test = {}
    with tempfile.TemporaryDirectory(prefix='token-monitor-node-interop-') as directory:
        root = Path(directory)
        secret = secrets.token_urlsafe(24)
        with service(args.hub, root / 'rust', secret) as (_, port, _, _):
            test['rust_compact'] = compact(port, secret, args.reference)
        javis = root / 'node'
        javis.mkdir()
        port = port_for_run()
        argv = ['node', '-e', JAVIS_HUB, str(args.reference), str(port), str(javis / 'devices.json'), '0']
        with host(argv, javis, dict(os.environ, TOKEN_MONITOR_SECRET=secret)) as process:
            ready(port, secret, 0, 'Node Hub', process)
            test['node_compact'] = compact(port, secret, args.reference)
        assert test['rust_compact'] == test['node_compact']
        if args.electron:
            args.electron = args.electron.resolve(strict=True)
            resources = args.electron.parent / 'resources'
            bundled = (resources / 'app.asar.unpacked' / 'node_modules' / '@tokscale'
                       / 'cli-win32-x64-msvc' / 'bin' / 'tokscale.exe')
            assert sha(bundled) == SCANNER_SHA256
            test['app_asar_sha256'] = sha(resources / 'app.asar')
            assert test['app_asar_sha256'] == '99a41e9c254d4fcdd54dee37b1b1858998276b172e63ac7a05a047f0bcb36415'
            with service(args.hub, root / 'electron-hub', secret) as (_, port, _, _):
                test['packaged_electron'] = packaged(args, port, secret, root / 'electron')
    test.update(hub_exe_sha256=sha(args.hub), scanner_sha256=sha(args.scanner),
                reference_hub_sha256=sha(args.reference / 'src/hub/server.js'),
                reference_uploader_sha256=sha(args.reference / 'src/shared/syncPayload.js'))
    output = json.dumps(test, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
