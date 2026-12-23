"""Generate a Windows support report from a profile filled with private values."""

import argparse
import json
from pathlib import Path
import tempfile

from native_desktop import isolated_usage_profile, running


SECRET = 'private-hub-secret'
FORBIDDEN_CHARACTERS = set('\\/@')


def private_values(root, directory):
    """Return values the report must leave out and save some of them in the app profile."""
    extra = root / 'private-source'
    extra.mkdir()
    (directory / 'collection.json').write_text(json.dumps({
        'extra_roots': {'codex': [str(extra)]}, 'cadence': 'every30_minutes',
        'preserve_deleted': True, 'catpaw': False, 'scan_wsl': False,
    }), encoding='utf-8')
    (directory / 'codex-proxy.json').write_text(json.dumps({
        'address': 'http://private-proxy.example:8080', 'bypass': 'private-bypass.example',
    }), encoding='utf-8')
    return [str(root), root.name, extra.name, SECRET, 'private-hub-name', 'private-proxy', 'private-bypass']


def fields(report):
    return dict(line.strip().split(': ', 1) for line in report.splitlines() if ': ' in line)


def replay(exe, scanner, root):
    directory, env, _, session = isolated_usage_profile(root)
    private = private_values(root, directory)
    # The app stays in the tray, so the replay does not take the keyboard focus.
    with running(exe, None, env, root / 'report.log', launch_args=('--start-in-tray',),
                 scanner=scanner) as (command, wait):
        command('saved-hub ' + json.dumps({'action': 'save', 'id': None, 'name': 'private-hub-name',
                                           'address': 'http://127.0.0.1:9', 'secret': SECRET}))
        wait(event='hubprofiles', error=False)
        command('support-report')
        report = wait(event='supportreport')['report']
    for value in private:
        assert value not in report, f'The report contains a private value\n{report}'
    assert not FORBIDDEN_CHARACTERS & set(report), report
    values = fields(report)
    expected = {'schemaVersion': '1', 'appRuntime': 'rust-desktop', 'platform': 'win32',
                'networkProxySource': 'setting', 'hubMode': 'client', 'hubTarget': 'loopback',
                'collectionMode': 'interval', 'intervalMs': '1800000'}
    assert expected.items() <= values.items(), report
    assert values['tokscaleVersion'] != 'unknown' and values['workingSetMb'] != 'unknown', report
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    exe, scanner = (path.resolve(strict=True) for path in (args.exe, args.scanner))
    with tempfile.TemporaryDirectory(prefix='token-monitor-support-') as temp:
        print(replay(exe, scanner, Path(temp)))


if __name__ == '__main__':
    main()
