"""Verify opt-in Windows usage publishing to separate Rust and Javis Hubs."""

import argparse
from datetime import datetime
import json
import os
from pathlib import Path
import platform
import secrets
import tempfile
import time
import uuid

from windows_activity import run_app
from windows_baseline import (RenderEvents, claude_turn, json_lines, port_for_run,
                              roots_and_settings, send_command, write_fixture)
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, request, sha, today
from windows_saved_hubs import client_state, quit_client, saved


def replay(args, root):
    rust_root, javis_root, client_root = (root / name for name in ('rust', 'javis', 'client'))
    _, rust_env = roots_and_settings(rust_root)
    write_fixture(rust_root, 'small')
    _, client_env = roots_and_settings(client_root)
    _, log, session, initial = write_fixture(client_root, 'small')
    assert initial == 350

    def append(turn):
        json_lines(log, [claude_turn(datetime.now().astimezone(), session, turn)], 'a')

    for turn in (2, 3):
        append(turn)
    javis_root.mkdir()
    rust_port, javis_port, local_port = (port_for_run() for _ in range(3))
    rust_secret, javis_secret, local_secret = (secrets.token_urlsafe(24) for _ in range(3))
    rust_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = rust_secret
    client_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = local_secret
    javis_env = dict(os.environ, TOKEN_MONITOR_SECRET=javis_secret)
    addresses = tuple(f'http://127.0.0.1:{port}' for port in (rust_port, javis_port, local_port))
    node = ['node', '-e', JAVIS_HUB, str(args.reference), str(javis_port),
            str(javis_root / 'devices.json'), '100']
    profile = Path(client_env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-profiles.json'

    def profiles():
        raw = profile.read_text(encoding='utf-8')
        assert all(secret not in raw for secret in (rust_secret, javis_secret, local_secret))
        return json.loads(raw)

    def one_publisher(port, secret, producer, tokens, interval=0):
        rows = request(port, '/api/devices', secret)['devices']
        hits = [device for device in rows if device['deviceId'] == producer]
        assert len(hits) == 1
        device = hits[0]
        assert device['projectsEnabled'] is False
        assert device['periods']['today']['totalTokens'] == tokens
        assert device.get('syncUploadIntervalMs', 0) == interval
        assert not device.get('nativeRanges') and not device.get('dailySessionPeriods')
        assert all(not period.get('sessions') and not period.get('projects')
                   for period in device['periods'].values())

    with host(command(args.exe, args.scanner, rust_port), rust_root, rust_env) as rust, \
            host(node, javis_root, javis_env) as javis:
        ready(rust_port, rust_secret, 350, 'Rust Hub', rust)
        ready(javis_port, javis_secret, 100, 'Javis Hub', javis)

        def first(process):
            events = RenderEvents(process)
            ready(local_port, local_secret, 770, 'client local Hub', process)
            _, mark, profile_state = saved(process, events, 'save', name='First Hub',
                                          address=addresses[0], secret=rust_secret)
            rust_id = profile_state['active']
            client_state(events, mark, 'connected', 350, rust_id)
            assert not profiles()['hubs'][0]['share_usage'] and 'producer_id' not in profiles()
            saved(process, events, 'share_usage', enabled=True)
            ready(rust_port, rust_secret, 1120, 'Rust Hub with shared usage', rust)
            producer = profiles()['producer_id']
            assert uuid.UUID(producer).version == 4
            one_publisher(rust_port, rust_secret, producer, 770)

            _, mark, profile_state = saved(process, events, 'save', name='Second Hub',
                                          address=addresses[1], secret=javis_secret)
            javis_id = profile_state['active']
            client_state(events, mark, 'connected', 100, javis_id)
            assert not profiles()['hubs'][1]['share_usage']
            saved(process, events, 'share_usage', enabled=True)
            ready(javis_port, javis_secret, 870, 'Javis Hub with shared usage', javis)
            one_publisher(javis_port, javis_secret, producer, 770)

            append(4)
            ready(javis_port, javis_secret, 1080, 'Javis Hub after local update', javis)
            ready(local_port, local_secret, 980, 'client local Hub after update', process)
            assert today(rust_port, rust_secret) == 1120

            _, mark, profile_state = saved(process, events, 'save', name='This computer',
                                          address=addresses[2], secret=local_secret)
            client_state(events, mark, 'connected', 980, profile_state['active'])
            saved(process, events, 'share_usage', enabled=True)
            assert not profiles()['hubs'][2]['share_usage']
            assert today(local_port, local_secret) == 980

            _, mark, _ = saved(process, events, 'select', id=rust_id)
            client_state(events, mark, 'connected', 1120, rust_id)
            ready(rust_port, rust_secret, 1330, 'Rust Hub after switch back', rust)
            quit_client(process)
            return rust_id, producer

        rust_id, producer = run_app(client_root, client_env, command(args.exe, args.scanner, local_port),
                                    first, True)
        profile.with_name('collection.json').write_text(
            json.dumps({'cadence': 'every30_minutes'}), encoding='utf-8')
        started = time.perf_counter()

        def restarted(process):
            events = RenderEvents(process)
            client_state(events, started, 'connected', 1330, rust_id)
            append(5)
            send_command(process, 'refresh')
            ready(rust_port, rust_secret, 1540, 'Rust Hub after client restart', rust)
            assert profiles()['producer_id'] == producer
            one_publisher(rust_port, rust_secret, producer, 1190, 1_800_000)

            saved(process, events, 'share_usage', enabled=False)
            assert not profiles()['hubs'][0]['share_usage']
            mark = time.perf_counter()
            append(6)
            send_command(process, 'refresh')
            events.wait(mark, render={'tokens': 1400})
            assert today(rust_port, rust_secret) == 1540
            assert today(javis_port, javis_secret) == 1080

            saved(process, events, 'share_usage', enabled=True)
            ready(rust_port, rust_secret, 1750, 'Rust Hub after reenable', rust)
            _, mark, _ = saved(process, events, 'save', id=rust_id, name='Replacement secret',
                               address=addresses[0], secret='generated-replacement-secret')
            client_state(events, mark, 'unauthorized', None, rust_id)
            assert not profiles()['hubs'][0]['share_usage']
            assert today(rust_port, rust_secret) == 1750
            quit_client(process)

        run_app(client_root, client_env, [str(args.exe), '--benchmark', '--scanner', str(args.scanner)],
                restarted, True)
    return {'rust_totals': [350, 1120, 1330, 1540, 1750],
            'javis_totals': [100, 870, 1080], 'local_host_totals': [770, 980],
            'off_by_default': True, 'only_selected_destination': True, 'own_hub_excluded': True,
            'stable_id_without_hosting': True, 'disabled_uploads_stopped': True,
            'slow_collection_interval_ms': 1_800_000,
            'replacement_secret_cleared_consent': True, 'stored_credentials_protected': True}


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-hub-usage-sender-') as directory:
        result = replay(args, Path(directory))
    result.update(windows_build=platform.version(), app_exe_sha256=sha(args.exe),
                  scanner_sha256=sha(args.scanner),
                  reference_hub_sha256=sha(args.reference / 'src/hub/server.js'))
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
