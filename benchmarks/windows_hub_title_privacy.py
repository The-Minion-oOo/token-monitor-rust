
"""Compare scoped title consent and stale upload revisions against the Node Hub."""

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import platform
import secrets
import tempfile
from urllib.error import URLError

from windows_baseline import port_for_run, repeat_until, roots_and_settings
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha
from windows_multi_device_hub import call


DEVICE = 'title-fixture'
FIRST = '00000000-0000-4000-8000-000000000001'
SECOND = '00000000-0000-4000-8000-000000000002'
CAPABILITIES = '/api/sync/content'
CONSENT = f'/api/sync/titles/{DEVICE}'


def replay(args, root, mode):
    def start_case(folder, enabled):
        port, secret = port_for_run(), secrets.token_urlsafe(24)
        if mode == 'rust':
            _, env = roots_and_settings(folder)
            env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
            argv = command(args.exe, args.scanner, port)
            if enabled:
                argv.append('--hub-session-titles')
        else:
            folder.mkdir(parents=True)
            env = dict(os.environ, TOKEN_MONITOR_SECRET=secret)
            script = JAVIS_HUB.replace("dataFile: state", f"dataFile: state, syncSessionTitles: {json.dumps(enabled)}")
            argv = ['node', '-e', script, str(args.reference), str(port), str(folder / 'devices.json'), '0']
        return argv, folder, env, port, secret

    disabled = start_case(root / 'disabled', False)
    with host(*disabled[:3]) as process:
        _, _, _, port, secret = disabled
        ready(port, secret, 0, f'{mode} default Hub', process)
        status, capability = call(port, secret, CAPABILITIES)
        assert status == 200 and capability['sessionTitles'] == {'enabled': False, 'scopedCleanup': True}
        status, response = call(port, secret, CONSENT, {'enabled': True}, 'PUT')
        assert status == 403 and response['error'] == 'forbidden'
        assert call(port, 'fixture-wrong-secret', CONSENT, {'enabled': False}, 'PUT')[0] == 401

    opted_in = start_case(root / 'enabled', True)
    _, _, _, port, secret = opted_in

    def put(enabled, owner=None, claim=False):
        payload = {'enabled': enabled}
        if owner is not None:
            payload['owner'] = owner
        if claim:
            payload['claim'] = True
        return call(port, secret, CONSENT, payload, 'PUT')

    def upload(generation):
        stamp = datetime.now(timezone.utc).isoformat().replace('+00:00', 'Z')
        result, ack = call(port, secret, '/api/ingest', {
            'deviceId': DEVICE, 'updatedAt': stamp, 'sessionTitleSyncGeneration': generation,
            'today': {'totalTokens': 7, 'sessions': {'codex:fixture': {
                'sessionId': 'fixture', 'client': 'codex', 'title': 'Generated   title',
                'preview': 'Generated private preview', 'totalTokens': 7
            }}}
        }, 'POST', minimal=True)
        assert result == 200
        return ack['upload']['revision']

    with host(*opted_in[:3]) as process:
        ready(port, secret, 0, f'{mode} opted-in Hub', process)
        status, capability = call(port, secret, CAPABILITIES)
        assert status == 200 and capability['sessionTitles'] == {'enabled': True, 'scopedCleanup': True}
        assert call(port, secret, CONSENT + '-legacy', {'enabled': True}, 'PUT')[1]['generation'] == 1
        assert call(port, secret, CONSENT, {'enabled': True, 'owner': None}, 'PUT')[0] == 400
        assert call(port, secret, CONSENT, {'enabled': True, 'claim': False}, 'PUT')[0] == 400

        assert put(True, FIRST, True) == (200, {'ok': True, 'enabled': True, 'generation': 1, 'owner': FIRST})
        baseline = upload(1)
        status, response = put(True, SECOND)
        assert status == 403 and response['error'] == 'title_owner_changed'
        assert put(True, SECOND, True) == (200, {'ok': True, 'enabled': True, 'generation': 2, 'owner': SECOND})
        delta_status, _ = call(port, secret, '/api/ingest/delta', {
            'deviceId': DEVICE, 'baseRevision': baseline,
            'patch': [{'op': 'replace', 'path': '/today/sessions/codex:fixture/title', 'value': 'Older title'}]
        }, 'POST', minimal=True)
        assert delta_status == 409
        assert put(False, FIRST) == (200, {'ok': True, 'enabled': True, 'generation': 2})

    with host(*opted_in[:3]) as process:
        # Persisted Javis usage and ephemeral Rust uploads can differ during startup.
        def available():
            try:
                status, capability = call(port, secret, CAPABILITIES)
            except (URLError, TimeoutError):
                return None
            return capability if status == 200 else None
        repeat_until(available, f'{mode} Hub title API after restart', process, timeout=25)
        assert put(False, FIRST) == (200, {'ok': True, 'enabled': True, 'generation': 2})
        upload(2)
        assert call(port, secret, f'/api/devices/{DEVICE}', method='DELETE')[0] == 200
        assert put(True, FIRST, True) == (200, {'ok': True, 'enabled': True, 'generation': 4, 'owner': FIRST})

    return {'default_off': True, 'legacy_opt_in': True, 'owner_claim': True, 'old_disable_ignored': True,
            'stale_delta': 409, 'restart_kept_generation': 2, 'delete_and_reclaim_generation': 4}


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-title-consent-') as temp:
        root = Path(temp)
        rust = replay(args, root / 'rust', 'rust')
        javis = replay(args, root / 'javis', 'javis')
    assert rust == javis
    result = {'rust': rust, 'javis': javis, 'app_exe_sha256': sha(args.exe),
              'scanner_sha256': sha(args.scanner), 'reference_hub_sha256': sha(args.reference / 'src/hub/server.js'),
              'windows_build': platform.version()}
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
