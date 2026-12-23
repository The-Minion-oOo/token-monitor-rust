"""Replay public status response formats without contacting a provider."""

import argparse
import json
import os
from pathlib import Path
import tempfile

from native_desktop import isolated_usage_profile, running


EXPECTED = {
    'claude': 'degraded',
    'openai': 'operational',
    'opencode': 'outage',
    'cursor': 'operational',
    'factory': 'operational',
    'kimi': 'outage',
    'github': 'degraded',
    'zed': 'outage',
    'deepseek': 'outage',
    'devin': 'unavailable',
    'minimax': 'operational',
    'minimax-intl': 'operational',
}


def status_fixture(path, payloads):
    data = {name: value if isinstance(value, str) else json.dumps(value)
            for name, value in payloads.items()}
    pending = path.with_suffix('.next')
    pending.write_text(json.dumps(data), encoding='utf-8')
    pending.replace(path)


def replay(exe, scanner, root):
    directory, env, _, _ = isolated_usage_profile(root)
    profile = None if os.name == 'nt' else directory
    fixture = directory / 'provider-status-fixture.json'
    settings = directory / 'provider-status.json'
    settings.write_text(json.dumps({'enabled': True, 'refresh': 'manual'}), encoding='utf-8')
    payloads = json.loads(Path(__file__).with_name('provider_status_fixtures.json').read_text(encoding='utf-8'))
    status_fixture(fixture, payloads)

    def observe(wait, **expected):
        if os.name == 'nt':
            return wait(event='providerstatus', status=expected)['status']
        return wait(provider_status=expected)['provider_status']

    with running(exe, profile, env, root / 'desktop.log', scanner=scanner) as (command, wait):
        if os.name == 'nt':
            wait(event='render', tokens=350)
        else:
            wait(page='Home', tokens=350)
        command('provider-status')
        first = observe(wait, active=True, revision=1, pending=False)
        assert {name: row['health'] for name, row in first['rows'].items()} == EXPECTED
        assert first['rows']['cursor']['incidents'] == 0
        assert first['rows']['github']['components'] == ['Copilot']
        assert first['rows']['deepseek']['scheduledMaintenance'] == 1
        command('overview' if os.name == 'nt' else 'dashboard')
        observe(wait, active=False, revision=1, pending=False)
        payloads['claude'] = {'status': {'indicator': 'critical'}}
        payloads['devin'] = {'status': {'indicator': 'none'}}
        status_fixture(fixture, payloads)
        command('provider-status-check')
        command('provider-status')
        cached = observe(wait, active=True, revision=1, pending=False)
        assert cached['rows']['claude']['health'] == 'degraded'
        command('provider-status-check')
        second = observe(wait, active=True, revision=2, pending=False)
        assert second['rows']['claude']['health'] == 'outage'
        assert second['rows']['devin']['health'] == 'operational'

    settings.write_text(json.dumps({'enabled': True, 'hidden': ['minimax'], 'refresh': 'manual'}),
                        encoding='utf-8')
    with running(exe, profile, env, root / 'restart.log', scanner=scanner) as (command, wait):
        command('provider-status')
        after_restart = observe(wait, active=True, revision=1, pending=False)
        assert set(after_restart['rows']) == set(EXPECTED).difference({'minimax'})

    return {'providers': len(EXPECTED), 'manual_verified': True, 'off_page_verified': True,
            'failed_source_recovered': True, 'saved_selection_verified': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', required=True, type=Path)
    parser.add_argument('--scanner', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True) if args.scanner is not None else None
    with tempfile.TemporaryDirectory(prefix='token-monitor-status-') as temp:
        print(json.dumps(replay(exe, scanner, Path(temp))))


if __name__ == '__main__':
    main()
