"""Replay native plugin placement using public, pinned Javis packages."""

import argparse
import base64
import json
import os
from pathlib import Path
import tempfile

from native_desktop import isolated_usage_profile, running


def package(source):
    manifest = json.loads((source / 'manifest.json').read_text(encoding='utf-8'))
    files = {}
    for name in manifest['files']:
        path = (source / name).resolve(strict=True)
        assert path.is_relative_to(source) and path.is_file()
        files[name] = base64.b64encode(path.read_bytes()).decode('ascii')
    return {'format': 2, 'manifest': manifest, 'files': files}


def replay(exe, scanner, root, reference):
    directory, env, _, _ = isolated_usage_profile(root)
    stock = package(reference / 'plugins' / 'quota-alerts')
    foreign = package(reference / 'tests' / 'fixtures' / 'trusted-plugin')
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
                placements=['settings'], supported=True)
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
        observe(wait, installed=False, settingsMounted=False, preferences=changed)
        write_package(modified)
        command('plugin-review')
        observe(wait, package='quota-alerts', supported=False, pending=False, installed=False)
        command('plugin-add')
        observe(wait, supported=False, installed=False, settingsMounted=False, preferences=changed)

        write_package(foreign)
        command('plugin-review')
        observe(wait, package='trusted-fixture', supported=False, pending=False,
                placements=['home', 'page', 'notch', 'edgeDock', 'tray', 'settings'],
                targetCount=9, settingsMounted=False)
        selection.write_text('{broken', encoding='utf-8')
        command('plugin-review')
        observe(wait, package=None, supported=False, pending=False, reviewError=True, installed=False)
        add(command, wait, changed)

    selection.unlink()
    with running(exe, profile, env, root / 'restart.log', scanner=scanner) as (command, wait):
        command('plugins')
        observe(wait, installed=True, settingsMounted=False, preferences=changed)
        command('plugin-settings')
        observe(wait, installed=True, settingsMounted=True, preferences=changed)
        command('plugins')
        observe(wait, installed=True, settingsMounted=False)
        command('plugin-remove')
        observe(wait, installed=False, settingsMounted=False, preferences=changed)
        stored = json.loads(settings.read_text(encoding='utf-8'))
        assert stored['quotaAlerts'] is None and stored['preferences'] == changed
        add(command, wait, changed)

    return {'settings_only_verified': True, 'declared_placements_verified': True,
            'modified_package_rejected': True, 'failed_review_cleared': True,
            'save_and_restart_verified': True, 'preferences_retained_after_remove': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path)
    parser.add_argument('--reference', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True) if args.scanner else None
    reference = args.reference.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-plugin-views-') as temp:
        print(json.dumps(replay(exe, scanner, Path(temp), reference)))


if __name__ == '__main__':
    main()
