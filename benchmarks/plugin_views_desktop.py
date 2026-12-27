"""Replay native plugin placement using public, pinned Javis packages."""

import argparse
import base64
import json
import os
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


def replay(exe, scanner, root, reference):
    directory, env, _, _ = isolated_usage_profile(root)
    stock = package(reference / FIXTURES['quota-alerts'][0])
    credits = package(reference / FIXTURES['openai-api-credit'][0])
    foreign = package(reference / FIXTURES['trusted-fixture'][0])
    windows = os.name == 'nt'  # Only the Windows app has the OpenAI credits.
    modified = {**stock, 'files': {**stock['files']}}
    code = base64.b64decode(modified['files']['backend.cjs']) + b'\n'
    modified['files']['backend.cjs'] = base64.b64encode(code).decode('ascii')
    profile = None if os.name == 'nt' else directory
    selection = directory / 'plugin-review.tmplugin'
    settings = directory / 'plugins-fixture.json'

    def write_package(value):
        selection.write_text(json.dumps(value, ensure_ascii=False), encoding='utf-8')

    def observe(wait, **fields):
        if os.name == 'nt':
            return wait(event='plugins', status=fields)['status']
        return wait(plugins=fields)['plugins']

    def add(command, wait, preferences):
        write_package(stock)
        command('plugin-review')
        observe(wait, package='quota-alerts', pending=False, reviewError=False,
                supported=True, **FIXTURES['quota-alerts'][1])
        command('plugin-add')
        observe(wait, installed=True, settingsMounted=False, preferences=preferences)
        command('plugin-settings')
        observe(wait, installed=True, settingsMounted=True, preferences=preferences)

    defaults = {'threshold': 10, 'lowQuota': False, 'recovery': False}
    changed = {'threshold': 22, 'lowQuota': True, 'recovery': True}
    with running(exe, profile, env, root / 'plugin.log', scanner=scanner) as (command, wait):
        command('plugins')
        observe(wait, installed=False, settingsMounted=False)
        add(command, wait, defaults)
        command('plugin-threshold 22')
        observe(wait, settingsMounted=True, preferences={'threshold': 22})
        command('plugin-threshold 100')
        observe(wait, settingsMounted=True, settingsError=True, preferences={'threshold': 22})
        command('plugin-low-on')
        observe(wait, settingsError=False, preferences={'threshold': 22, 'lowQuota': True})
        command('plugin-recovery-on')
        observe(wait, settingsError=False, preferences=changed)
        command('plugins')
        observe(wait, installed=True, settingsMounted=False)
        command('plugin-remove')
        removed = observe(wait, installed=False, settingsMounted=False, preferences=changed)
        saved = settings.read_bytes()
        write_package(modified)
        command('plugin-review')
        observe(wait, package='quota-alerts', supported=False, pending=False, installed=False)
        command('plugin-add')
        observe(wait, supported=False, installed=False, settingsMounted=False, preferences=changed)

        write_package(credits)
        command('plugin-review')
        observe(wait, package='openai-api-credit', packageVersion='0.1.0', supported=windows,
                installed=False, pending=False, **FIXTURES['openai-api-credit'][1])
        for action in ('plugin-settings',) if windows else ('plugin-add', 'plugin-settings'):
            command(action)
            observe(wait, package='openai-api-credit', installed=False, settingsMounted=False,
                    revision=removed['revision'])

        write_package(foreign)
        command('plugin-review')
        observe(wait, package='trusted-fixture', supported=False, pending=False,
                settingsMounted=False, **FIXTURES['trusted-fixture'][1])
        command('plugin-add')
        observe(wait, package='trusted-fixture', supported=False, installed=False,
                settingsMounted=False, revision=removed['revision'])
        assert settings.read_bytes() == saved
        selection.write_text('{broken', encoding='utf-8')
        command('plugin-review')
        failed = observe(wait, package=None, supported=False, pending=False,
                         reviewError=True, installed=False)
        assert failed['contentDigest'] is None and failed['limitsModules'] is None
        add(command, wait, changed)

    selection.unlink()
    with running(exe, profile, env, root / 'restart.log', scanner=scanner) as (command, wait):
        command('plugins')
        observe(wait, installed=True, settingsMounted=False, preferences=changed)
        command('plugin-settings')
        observe(wait, installed=True, settingsMounted=True, preferences=changed)
        command('plugins')
        observe(wait, installed=True, settingsMounted=False)
        write_package(credits)
        command('plugin-review')
        observe(wait, package='openai-api-credit', pending=False, supported=windows,
                installed=True, settingsMounted=False, preferences=changed)
        command('plugin-remove')
        observe(wait, installed=False, settingsMounted=False, preferences=changed)
        stored = json.loads(settings.read_text(encoding='utf-8'))
        assert stored['quotaAlerts'] is None and stored['preferences'] == changed
        add(command, wait, changed)

    return {'settings_only_verified': True, 'credits_review_only': True,
            'declared_placements_verified': True, 'review_only_preserved_settings': True,
            'modified_package_rejected': True, 'failed_review_cleared': True,
            'save_and_restart_verified': True, 'preferences_retained_after_remove': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--exe', type=Path)
    mode.add_argument('--manifest-tool', type=Path)
    parser.add_argument('--scanner', type=Path)
    parser.add_argument('--reference', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    reference = args.reference.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-plugin-views-') as temp:
        if args.manifest_tool:
            tool = args.manifest_tool.resolve(strict=True)
            result = manifest_replay(tool, Path(temp), reference)
        else:
            exe = args.exe.resolve(strict=True)
            scanner = args.scanner.resolve(strict=True) if args.scanner else None
            result = replay(exe, scanner, Path(temp), reference)
        print(json.dumps(result))


if __name__ == '__main__':
    main()
