"""Replay the Linux AppImage with a generated profile and no scanner override."""

import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import shlex
import shutil
import tempfile

from headless_agent import write_claude, write_codex
from linux_desktop import isolated_env
from linux_tray import verify_launch_entry
from native_desktop import running


def replay(image, scanner, backend, root):
    env = isolated_env(root)
    for key in ('APPIMAGE', 'APPDIR', 'TARGET_APPIMAGE', 'APPIMAGE_EXTRACT_AND_RUN', 'NO_CLEANUP'):
        env.pop(key, None)
    def runtime_env(name):
        runtime = root / name
        runtime.mkdir(mode=0o700)
        return dict(env, TMPDIR=str(runtime) + '/')

    prefix = ('--appimage-extract-and-run',)
    home = Path(env['HOME'])
    entry = Path(env['XDG_CONFIG_HOME']) / 'autostart' / 'token-monitor-rust.desktop'
    applications = home / 'Applications'
    applications.mkdir(parents=True, exist_ok=True)
    image = Path(shutil.copy2(image, applications / 'Token Monitor Rust.AppImage'))
    sentinel = root / 'tokscale'
    sentinel.write_text('#!/bin/sh\ntouch "$0.used"\nexit 97\n', encoding='utf-8')
    sentinel.chmod(0o755)
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)

    with running(image, None, runtime_env('first'), root / 'first.log', launch_args=prefix) as (command, wait):
        wait(backend=backend, page='Home', tokens=350, stale=False, start_at_login='off')
        command('dashboard')
        wait(page='Dashboard', tokens=350, model_rows=2)
        write_codex(home, now, 2, codex)
        command('refresh')
        wait(page='Dashboard', tokens=490, stale=False)
        command('login-on')
        wait(start_at_login='on')
        verify_launch_entry(entry, image)

    moved = image.with_name('Moved Token Monitor Rust.AppImage')
    image.rename(moved)
    with running(moved, None, runtime_env('moved'), root / 'moved.log', launch_args=prefix) as (command, wait):
        wait(backend=backend, tokens=490, stale=False, start_at_login='earlierEntry')
        verify_launch_entry(entry, image)
        command('login-off')
        wait(start_at_login='off')
        assert not entry.exists()
        command('login-on')
        wait(start_at_login='on')
        verify_launch_entry(entry, moved)
        command('login-off')
        wait(start_at_login='off')
        assert not entry.exists()

    override = root / 'explicit scanner'
    override.write_text(f'#!/bin/sh\ntouch "$0.used"\nexec {shlex.quote(str(scanner))} "$@"\n', encoding='utf-8')
    override.chmod(0o755)
    with running(moved, None, runtime_env('override'), root / 'override.log',
                 launch_args=prefix, scanner=override) as (_, wait):
        wait(backend=backend, tokens=490, stale=False)
    assert (root / 'explicit scanner.used').exists() and not (root / 'tokscale.used').exists()
    return {'backend': backend, 'bundled_scanner': True, 'explicit_override': True,
            'today_first': 350, 'today_after_edit': 490, 'retained_after_move': True,
            'stable_sign_in': True, 'sign_in_repaired_after_move': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--image', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--backend', choices=['x11', 'wayland'], required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-appimage-') as directory:
        result = replay(args.image.resolve(strict=True), args.scanner.resolve(strict=True),
                        args.backend, Path(directory))
    print(json.dumps(result))


if __name__ == '__main__':
    main()
