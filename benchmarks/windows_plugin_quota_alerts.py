"""Replay Codex quota alerts through the Windows app and the stock Javis evaluator."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from native_desktop import isolated_usage_profile, running
from plugin_views_desktop import package
from windows_quota_history import mock_codex

READINGS = [9, 9, 10, 100, 100]


def reference_events(source, values):
    script = """
const { evaluate } = require(process.argv[1]);
const values = JSON.parse(process.argv[2]);
const lows = new Set(), observations = new Map();
const start = Date.parse('2026-01-01T00:00:00Z');
const reset = new Date(start + 3600000).toISOString();
const events = values.map((remainingPercent, offset) => {
  const now = start + 1000 * offset;
  const row = { provider: 'codex', providerLabel: 'Codex', accountId: 'fixture',
    identityAvailable: true, updatedAt: new Date(now).toISOString(), status: 'ok',
    windows: [{ kind: 'session', metric: 'percent', displayLabel: 'Session',
      windowMinutes: 300, remainingPercent, resetsAt: reset }] };
  return evaluate([row], 10, lows, now, observations).triggered.map(({event}) => event);
});
console.log(JSON.stringify(events));
"""
    output = subprocess.check_output(
        ['node', '-e', script, str(source / 'evaluator.cjs'), json.dumps(values)],
        text=True, timeout=10,
    )
    events = json.loads(output)
    assert events == [['low'], [], ['restored'], ['full'], []]
    return events


def replay(exe, scanner, root, reference):
    directory, env, _, _ = isolated_usage_profile(root)
    source = reference / 'plugins' / 'quota-alerts'
    (directory / 'plugin-review.tmplugin').write_text(
        json.dumps(package(source), ensure_ascii=False), encoding='utf-8',
    )
    mock_codex(root)
    env['PATH'] = str(root) + os.pathsep + env['PATH']
    fixture = Path(env['CODEX_HOME']) / 'mock-quota-replies.txt'
    ledger = directory / 'quota-alerts-fixture.json'
    settings_path = directory / 'plugins-fixture.json'
    user = 'fixture-quota-user'
    workspace = 'fixture-quota-workspace'
    forbidden = (user, workspace, str(root))

    def write(remaining, *, identified=True, expired=False, weekly_only=False, incomplete=False):
        reset = int(time.time()) + (-2 if expired else 3600)
        identity = {'account': None}
        if identified:
            identity = {'account': {'type': 'chatgpt'}, 'userId': user,
                        'workspaceRouting': {'chatgptAccountId': workspace}}
        rate = {'usedPercent': 100 - remaining,
                'windowDurationMins': 10080 if weekly_only else 300, 'resetsAt': reset}
        limits = {'rateLimits': {'primary': rate}}
        if incomplete:
            limits['rateLimits'] = {'primary': {**rate, 'usedPercent': 105}, 'secondary': rate}
        fixture.write_text(''.join(json.dumps({'id': number, 'result': result}) + '\n'
                                   for number, result in enumerate(({}, limits, identity, identity), 1)),
                           encoding='utf-8')

    def observe(wait, **fields):
        return wait(event='plugins', status=fields)['status']

    def configure(command, wait, setting):
        command('plugins')
        observe(wait, settingsMounted=False, installed=True)
        command('plugin-settings')
        observe(wait, settingsMounted=True)
        command('plugin-delivery-' + ('on' if setting else 'off'))
        observe(wait, settingsMounted=True, deliveryEnabled=setting)

    def read(command, wait, remaining, accepted, *, visible=False, **options):
        write(remaining, **options)
        command('codex-limits')
        return observe(wait, settingsMounted=False, quotaAlerts={
            'accepted': accepted, 'visible': visible,
        })

    with running(exe, None, env, root / 'alerts.log', scanner=scanner,
                 forbidden=forbidden) as (command, wait):
        command('plugins')
        observe(wait, installed=False)
        command('plugin-review')
        observe(wait, pending=False, supported=True)
        command('plugin-add')
        observe(wait, installed=True, deliveryEnabled=False)
        command('plugin-settings')
        observe(wait, settingsMounted=True)
        command('plugin-low-on')
        observe(wait, preferences={'lowQuota': True})
        command('plugin-recovery-on')
        observe(wait, preferences={'recovery': True})
        read(command, wait, 9, 0)
        assert not ledger.exists()

        configure(command, wait, True)
        for options in ({'identified': False}, {'expired': True}, {'weekly_only': True}):
            result = read(command, wait, 9, 0, **options)
            assert result['quotaAlerts']['last'] is None and not ledger.exists()

        stock = reference_events(source, READINGS)
        for count, (remaining, events) in enumerate(zip(READINGS, stock, strict=True), 1):
            result = read(command, wait, remaining, count, visible=bool(events))
            if events:
                assert result['quotaAlerts']['last'] == events[0]
            if count == 1:
                result = read(command, wait, 100, count, incomplete=True)
                assert result['quotaAlerts']['last'] == 'low'
        read(command, wait, 9, 6, visible=True)

    with running(exe, None, env, root / 'restart.log', scanner=scanner,
                 forbidden=forbidden) as (command, wait):
        same_episode = read(command, wait, 9, 1)
        assert same_episode['quotaAlerts']['last'] is None
        original = settings_path.read_text(encoding='utf-8')
        replacement = settings_path.with_suffix('.new')
        replacement.write_text('{invalid', encoding='utf-8')
        replacement.replace(settings_path)
        bad_settings = read(command, wait, 9, 1)
        assert not bad_settings['installed'] and bad_settings['settingsError']
        replacement.write_text(original, encoding='utf-8')
        replacement.replace(settings_path)
        recovered = read(command, wait, 9, 1)
        assert recovered['installed'] and not recovered['settingsError']
        edited = json.loads(original)
        edited.update(windowsQuotaDelivery=False, revision=edited['revision'] + 1)
        replacement.write_text(json.dumps(edited), encoding='utf-8')
        replacement.replace(settings_path)
        opted_out = read(command, wait, 9, 1)
        assert not opted_out['deliveryEnabled']
        configure(command, wait, True)
        read(command, wait, 9, 2, visible=True)
        command('plugins')
        observe(wait, quotaAlerts={'visible': False})
        command('plugin-remove')
        observe(wait, installed=False, deliveryEnabled=False)

    settings = json.loads(settings_path.read_text(encoding='utf-8'))
    assert settings['preferences'] == {'lowQuota': True, 'threshold': 10, 'recovery': True}
    assert not settings['windowsQuotaDelivery']
    assert not (directory / 'quota-alerts.json').exists()
    return {'stock_events': [kind for events in stock for kind in events],
            'separate_opt_in': True, 'unverified_windows_ignored': True,
            'restart_deduplicated': True, 'settings_read_recovered': True, 'external_opt_out': True,
            'removal_disabled_delivery': True, 'fixture_state_isolated': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--exe', type=Path)
    mode.add_argument('--reference-only', action='store_true')
    parser.add_argument('--scanner', type=Path)
    parser.add_argument('--reference', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    reference = args.reference.resolve(strict=True)
    if args.reference_only:
        print(json.dumps(reference_events(reference / 'plugins' / 'quota-alerts', READINGS)))
        return
    if os.name != 'nt':
        parser.error('The desktop replay requires Windows with OpenGL')
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True) if args.scanner else None
    with tempfile.TemporaryDirectory(prefix='token-monitor-quota-alerts-') as temp:
        print(json.dumps(replay(exe, scanner, Path(temp), reference)))


if __name__ == '__main__':
    main()
