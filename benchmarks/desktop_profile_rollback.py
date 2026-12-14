"""Exercise a macOS or Linux profile across two verified desktop packages."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from headless_agent import write_codex
from native_desktop import isolated_usage_profile, running


def saved_files(profile):
    return {path.relative_to(profile): digest(path) for path in profile.rglob('*') if path.is_file()}


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def prepare(previous, current, working, env, is_mac):
    applications = Path(env['HOME']) / 'Applications'
    applications.mkdir(parents=True)
    apps = []
    for version, package in [('Earlier', previous), ('Current', current)]:
        if is_mac:
            bundle = applications / f'Token Monitor Rust {version}.app'
            subprocess.run(['ditto', str(package), str(bundle)], check=True, timeout=45)
            subprocess.run(['codesign', '--verify', '--deep', '--strict', str(bundle)], check=True)
            apps.append(bundle / 'Contents/MacOS/token-monitor-rust')
        else:
            image = applications / f'Token Monitor Rust {version}.AppImage'
            shutil.copyfile(package, image)
            image.chmod(0o700)
            apps.append(image)
    if not is_mac:
        for variable in ('APPIMAGE', 'APPDIR', 'TARGET_APPIMAGE', 'APPIMAGE_EXTRACT_AND_RUN', 'NO_CLEANUP'):
            env.pop(variable, None)
        runtime = working / 'appimage temporary files'
        runtime.mkdir(mode=0o700)
        env['TMPDIR'] = str(runtime) + '/'
    return apps


def replay(previous, current, backend, root):
    profile, env, stamp, active = isolated_usage_profile(root)
    is_mac = sys.platform == 'darwin'
    earlier, current = prepare(previous, current, root, env, is_mac)
    earlier_digest, current_digest = digest(earlier), digest(current)
    if earlier_digest == current_digest:
        raise ValueError('The two desktop binaries are identical')
    prefix = () if is_mac else ('--appimage-extract-and-run',)
    initial_zoom, current_zoom = (110, 120) if is_mac else (120, 130)

    def run(exe, attempt):
        return running(exe, profile, env, root / f'{attempt}.log', launch_args=prefix)

    def expect(wait, page, theme, zoom, tokens=490):
        if is_mac:
            return wait(page=page, theme=theme, zoom=zoom, tokens=tokens)
        return wait(backend=backend, page=page, tokens=tokens, settings={'zoom': zoom, 'theme': theme})

    def change(command, wait, theme, zoom, tokens):
        command('settings')
        command('theme-' + theme)
        command('zoom-in' if is_mac else f'zoom {zoom}')
        expect(wait, 'Settings', theme, zoom, tokens)

    with run(earlier, 'initial') as (command, wait):
        wait(page='Home', tokens=350)
        change(command, wait, 'light', initial_zoom, 350)
    backup = root / 'earlier stopped profile'
    shutil.copytree(profile, backup)
    previous_state = saved_files(backup)
    assert previous_state == saved_files(profile) and previous_state
    write_codex(Path(env['HOME']), stamp, 2, active)
    with run(current, 'upgrade') as (command, wait):
        expect(wait, 'Home', 'light', initial_zoom)
        change(command, wait, 'dark', current_zoom, 490)

    retained = root / 'upgraded stopped profile'
    profile.rename(retained)
    retained_state = saved_files(retained)
    restoring = root / 'restore pending'
    shutil.copytree(backup, restoring)
    assert previous_state == saved_files(restoring)
    restoring.rename(profile)
    with run(earlier, 'rollback') as (_, wait):
        expect(wait, 'Home', 'light', initial_zoom)
    profile.rename(root / 'tested rollback profile')
    assert retained_state == saved_files(retained)
    retained.rename(profile)
    with run(current, 'reopen') as (_, wait):
        expect(wait, 'Home', 'dark', current_zoom)
    return {'backend': backend or 'macos', 'prior_settings_retained': True,
            'earlier_sha256': earlier_digest, 'current_sha256': current_digest,
            'earlier_profile_restored': True, 'new_profile_reopened': True,
            'today_after_upgrade_and_rollback': 490}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--current', type=Path, required=True)
    parser.add_argument('--backend', choices=('x11', 'wayland'))
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    if sys.platform not in ('darwin', 'linux') or (sys.platform == 'linux') != (args.backend is not None):
        parser.error('Use native macOS or Linux with a selected display backend')
    with tempfile.TemporaryDirectory(prefix='token-monitor-profile-rollback-') as folder:
        print(json.dumps(replay(args.previous.resolve(strict=True), args.current.resolve(strict=True),
                               args.backend, Path(folder))))


if __name__ == '__main__':
    main()
