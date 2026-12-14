"""Check outbound Windows title sharing and cleanup against both Hubs."""

import argparse
from datetime import datetime
import json
import os
from pathlib import Path
import platform
import secrets
import tempfile
from threading import Event
from urllib.error import HTTPError
import uuid

from windows_activity import run_app
from windows_baseline import (RenderEvents, json_lines, port_for_run, repeat_until,
                              roots_and_settings, send_command, write_fixture)
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, request, sha
from windows_hub_session_sender import negotiation_proxy
from windows_multi_device_hub import call
from windows_saved_hubs import client_state, quit_client, saved


TITLE = 'Generated index title'
NEXT_TITLE = 'Generated updated title'
PREVIEW = 'Generated private preview canary'
START_TOKENS = 350


def pages(port, secret, device, generation, title, daily=True):
    route = f'/api/fixed-ranges?deviceId={device}'
    day = datetime.now().astimezone().date().isoformat()
    try:
        index = request(port, route, secret)
        dated = request(port, route + '&daily=1', secret)
        if (index['revision'] != dated['revision']
                or index.get('titleGeneration') != generation
                or dated.get('titleGeneration') != generation
                or (day in dated['ranges']) != daily):
            return None
        windows = [(route, index, 'last7')]
        if daily:
            assert len(dated['ranges']) == 31
            windows.append((route + '&daily=1', dated, day))
        for base, index, key in windows:
            section = index['ranges'][key]
            assert section['sessions'] == 2 and section['totals']['totalTokens'] == START_TOKENS
            rows = [
                row for page in range(section['firstPage'], section['firstPage'] + section['pageCount'])
                for _, kind, _, row in request(
                    port, f"{base}&revision={index['revision']}&page={page}", secret)['rows']
                if kind == 'sessions'
            ]
            assert {row['client']: row['totalTokens'] for row in rows} == {'codex': 140, 'claude': 210}
            observed = {row['client']: row['title'] for row in rows if row.get('title')}
            if observed != ({'codex': title} if title else {}):
                return None
            assert PREVIEW not in json.dumps(rows)
        return index['revision']
    except HTTPError as error:
        if error.code not in (404, 409):
            raise
        return None


def replay(args, root, mode, fallback=False):
    host_root, source_root = root / 'hub', root / 'producer'
    _, source_env = roots_and_settings(source_root)
    codex_log, _, _, _ = write_fixture(source_root, 'small')
    codex_id = codex_log.stem[-36:]
    index = source_root / 'home' / '.codex' / 'session_index.jsonl'
    json_lines(index, [{'id': codex_id, 'thread_name': '  Generated   index title  '}])
    json_lines(codex_log, [{'type': 'response_item', 'payload': {
        'type': 'message', 'role': 'user', 'content': [{'type': 'input_text', 'text': PREVIEW}],
    }}], 'a')
    token = secrets.token_urlsafe(24)
    port = port_for_run()
    if mode == 'rust':
        _, host_env = roots_and_settings(host_root)
        host_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = token
        argv = command(args.exe, args.scanner, port) + ['--hub-session-titles']
    else:
        host_root.mkdir(parents=True)
        host_env = dict(os.environ, TOKEN_MONITOR_SECRET=token)
        script = JAVIS_HUB.replace('dataFile: state', 'dataFile: state, syncSessionTitles: true')
        argv = ['node', '-e', script, str(args.reference), str(port), str(host_root / 'devices.json'), '0']
    app = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
    profile = Path(source_env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-profiles.json'
    blocked, attempted_cleanup, leaked = Event(), Event(), Event()
    wire_claims = []
    wire_intents = []

    def intercept(method, path, payload):
        if PREVIEW.encode() in payload or codex_id.encode() in payload:
            leaked.set()
        if path == '/api/ingest' and (TITLE.encode() in payload or NEXT_TITLE.encode() in payload):
            leaked.set()
        if method == 'PUT' and path.startswith('/api/sync/titles/'):
            data = json.loads(payload)
            wire_intents.append('claim' if data.get('claim') else
                                'renew' if data.get('enabled') else 'revoke')
            if data.get('claim'):
                wire_claims.append(data['owner'])
            if data.get('enabled') is False and blocked.is_set():
                attempted_cleanup.set()
                return 503
        return None

    def profile_state():
        return json.loads(profile.read_text(encoding='utf-8'))

    def wait_pages(process, device, generation, title):
        try:
            return repeat_until(lambda: pages(port, token, device, generation, title, not fallback),
                                'published session title state', process, timeout=55)
        except TimeoutError as error:
            state = profile_state()
            grant = next((hub.get('title_grant') for hub in state['hubs']), None)
            raise AssertionError(
                f'{mode}, fallback={fallback}, expected generation={generation}, '
                f'grant={(grant["armed"], grant["ready"]) if grant else None}, '
                f'intents={wire_intents[-30:]}, pending={len(state.get("title_cleanup", []))}'
            ) from error

    def producer(process):
        events = RenderEvents(process)
        _, marker, state = saved(process, events, 'save', name='Fixture Hub',
                                 address=f'http://127.0.0.1:{sender_port}', secret=token)
        client_state(events, marker, 'connected', 0, state['active'])
        saved(process, events, 'share_usage', enabled=True)
        ready(port, token, START_TOKENS, 'aggregate usage', hub)
        device = profile_state()['producer_id']
        saved(process, events, 'share_sessions', enabled=True)
        wait_pages(process, device, None, None)
        assert not wire_claims

        saved(process, events, 'share_titles', enabled=True)
        original = wait_pages(process, device, 1, TITLE)
        assert len(wire_claims) == 1
        json_lines(index, [{'id': codex_id, 'thread_name': NEXT_TITLE}], 'a')
        renamed = wait_pages(process, device, 1, NEXT_TITLE)
        assert renamed != original
        json_lines(index, [{'id': codex_id, 'thread_name': TITLE}], 'a')
        reverted = wait_pages(process, device, 1, TITLE)
        assert reverted not in (original, renamed)

        other_owner = str(uuid.uuid4())
        policy = f'/api/sync/titles/{device}'
        status, body = call(port, token, policy, {'enabled': True, 'owner': other_owner, 'claim': True}, 'PUT')
        assert status == 200 and body['generation'] == 2
        send_command(process, 'refresh')
        repeat_until(lambda: ('title_grant' not in profile_state()['hubs'][0]) or None,
                     'old owner retired', process, timeout=50)
        assert len(wire_claims) == 1
        wait_pages(process, device, None, None)
        status, body = call(port, token, policy, {'enabled': True, 'owner': other_owner}, 'PUT')
        assert status == 200 and body['generation'] == 2

        saved(process, events, 'share_titles', enabled=True)
        titled = wait_pages(process, device, 3, TITLE)
        assert len(wire_claims) == 2
        blocked.set()
        saved(process, events, 'share_titles', enabled=False)
        assert attempted_cleanup.wait(timeout=20)
        assert profile_state()['title_cleanup'][0]['owner'] == wire_claims[1]
        assert token not in profile.read_text(encoding='utf-8')
        saved(process, events, 'remove', id=state['active'])
        assert not profile_state()['hubs'] and profile_state()['title_cleanup']
        quit_client(process)
        return device, titled

    def restarted(process):
        blocked.clear()
        repeat_until(lambda: (not profile_state().get('title_cleanup')) or None,
                     'remembered cleanup with no saved connection', process, timeout=45)
        assert call(port, token, f'/api/sync/titles/{device}', {
            'enabled': True, 'owner': wire_claims[1],
        }, 'PUT')[0] == 403
        route = f'/api/fixed-ranges?deviceId={device}'
        try:
            request(port, f'{route}&revision={titled}&page=0', token)
        except HTTPError as error:
            assert error.code in (404, 409)
        else:
            raise AssertionError('An old titled revision can still be read')
        if not fallback:
            wait_pages(process, device, None, None)
        assert not leaked.is_set()
        quit_client(process)

    with host(argv, host_root, host_env) as hub, negotiation_proxy(
            port, 'reject-daily' if fallback else None, intercept) as (sender_port, seen):
        ready(port, token, 0, mode, hub)
        device, titled = run_app(source_root, source_env, app, producer, True)
        run_app(source_root, source_env, app, restarted, True)
        assert bool(seen['daily_rejections']) == fallback
    return {'default_off': True, 'codex_index_only': True, 'title_update': True,
            'different_owner_not_replaced': True, 'offline_cleanup_after_restart': True,
            'old_revision_unreadable': True, 'preview_and_native_id_not_sent': True,
            'daily_usage_retained': not fallback}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    for option in ('exe', 'scanner', 'reference', 'output'):
        parser.add_argument(f'--{option}', type=Path, required=True)
    args = parser.parse_args()
    for option in ('exe', 'scanner', 'reference'):
        setattr(args, option, getattr(args, option).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256
    with tempfile.TemporaryDirectory(prefix='token-monitor-title-sender-') as directory:
        root = Path(directory)
        result = {mode: replay(args, root / mode, mode) for mode in ('rust', 'javis')}
        assert result['rust'] == result['javis']
        result['named_fallback'] = replay(args, root / 'fallback', 'javis', fallback=True)
    result.update(windows_build=platform.version(), app_exe_sha256=sha(args.exe),
                  scanner_sha256=sha(args.scanner),
                  reference_hub_sha256=sha(args.reference / 'src/hub/server.js'))
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
