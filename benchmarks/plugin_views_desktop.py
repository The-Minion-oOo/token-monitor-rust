"""Replay the settings of Quota alerts, and read public, pinned Javis packages."""

import argparse
import base64
import json
from pathlib import Path
import subprocess
import tempfile

from native_desktop import isolated_usage_profile, running

FIXTURES = {
    'quota-alerts': ('plugins/quota-alerts', dict(
        fileCount=23, hostSettings=False, limitsModules=0, placements=['settings'], targetCount=0,
        contentDigest='0f53ffeea052b42905a90bef482782c2afe3d23ae858ff1c90ab5016ecac8fe5',
    )),
    'openai-api-credit': ('plugins/openai-api-credit', dict(
        fileCount=18, hostSettings=True, limitsModules=1, placements=['settings'], targetCount=0,
        contentDigest='603b436f91310a129e620d26b9ceab656c1821021a52672bb864d5003acd56be',
    )),
    'trusted-fixture': ('tests/fixtures/trusted-plugin', dict(
        fileCount=2, hostSettings=False, limitsModules=0,
        placements=['home', 'page', 'notch', 'edgeDock', 'tray', 'settings'], targetCount=9,
        contentDigest='6ccb0dad7f698ebd2118951abcc3582f1c8a321f1b71a98d5e3650340fcd8250',
    )),
}


def package(source):
    manifest = json.loads((source / 'manifest.json').read_text(encoding='utf-8'))
    files = {}
    for name in manifest['files']:
        path = (source / name).resolve(strict=True)
        assert path.is_relative_to(source) and path.is_file()
        files[name] = base64.b64encode(path.read_bytes()).decode('ascii')
    return {'format': 2, 'manifest': manifest, 'files': files}


def manifest_replay(tool, root, reference):
    verified = []
    for name, (path, expected) in FIXTURES.items():
        selection = root / 'plugin-review.tmplugin'
        selection.write_text(json.dumps(package(reference / path), ensure_ascii=False), encoding='utf-8')
        report = json.loads(subprocess.check_output([tool, selection], encoding='utf-8', timeout=10))
        actual = {'fileCount': report['files'], 'hostSettings': report['hostSettings'],
                  'limitsModules': report['limitsModules'], 'contentDigest': report['contentDigest'],
                  'placements': [surface for view in report['views'] for surface in view['surfaces']],
                  'targetCount': sum(len(view['targets']) for view in report['views'])}
        assert report['id'] == name and actual == expected, name
        verified.append(name)
    return {'manifest_packages_verified': verified}


def replay(exe, scanner, root):
    directory, env, _, _ = isolated_usage_profile(root)
    settings = directory / 'plugins-fixture.json'

    def observe(wait, **fields):
        return wait(event='plugins', status=fields)['status']

    defaults = {'threshold': 10, 'lowQuota': False, 'recovery': False}
    changed = {'threshold': 22, 'lowQuota': True, 'recovery': True}
    with running(exe, None, env, root / 'plugin.log', scanner=scanner) as (command, wait):
        command('plugins')
        observe(wait, enabled=False, settingsMounted=True, dashboardPages=[], preferences=defaults)
        command('plugin-settings')
        observe(wait, enabled=False, settingsMounted=True)
        assert not settings.exists()
        command('plugin-threshold 22')
        observe(wait, enabled=False, preferences={'threshold': 22})
        command('plugin-threshold 100')
        observe(wait, settingsError=True, preferences={'threshold': 22})
        command('plugin-low-on')
        observe(wait, settingsError=False, preferences={'threshold': 22, 'lowQuota': True})
        command('plugin-recovery-on')
        observe(wait, settingsError=False, preferences=changed)
        command('plugin-enable')
        observe(wait, enabled=True, preferences=changed)

    with running(exe, None, env, root / 'restart.log', scanner=scanner) as (command, wait):
        command('plugins')
        observe(wait, enabled=True, settingsMounted=True, preferences=changed)
        command('plugin-disable')
        observe(wait, enabled=False, preferences=changed)
        command('plugin-enable')
        observe(wait, enabled=True, preferences=changed)
        command('plugin-forget')
        observe(wait, enabled=False, preferences=defaults)
        stored = json.loads(settings.read_text(encoding='utf-8'))
        assert stored['quotaAlerts'] is None and stored['preferences'] == defaults

    return {'off_at_first': True, 'choices_kept_before_enabling': True,
            'save_and_restart_verified': True, 'saved_data_deleted': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--exe', type=Path)
    mode.add_argument('--manifest-tool', type=Path)
    parser.add_argument('--scanner', type=Path)
    parser.add_argument('--reference', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    if args.manifest_tool and not args.reference:
        parser.error('The packages need --reference')
    with tempfile.TemporaryDirectory(prefix='token-monitor-plugin-views-') as temp:
        if args.manifest_tool:
            tool = args.manifest_tool.resolve(strict=True)
            result = manifest_replay(tool, Path(temp), args.reference.resolve(strict=True))
        else:
            exe = args.exe.resolve(strict=True)
            scanner = args.scanner.resolve(strict=True) if args.scanner else None
            result = replay(exe, scanner, Path(temp))
        print(json.dumps(result))


if __name__ == '__main__':
    main()
