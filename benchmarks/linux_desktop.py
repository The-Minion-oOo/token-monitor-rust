"""Replay an isolated Linux desktop session on the selected display backend."""

import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import shutil
import tempfile

from headless_agent import write_claude, write_codex
from native_desktop import running


def isolated_env(root):
    home = root / 'home'
    return dict(os.environ, HOME=str(home), CODEX_HOME=str(home / '.codex'),
                CLAUDE_CONFIG_DIR=str(home / '.claude'), TZ='UTC',
                PATH=str(root) + os.pathsep + os.environ.get('PATH', ''),
                TOKSCALE_PRICING_CACHE_ONLY='1',
                XDG_CONFIG_HOME=str(root / 'config'), XDG_DATA_HOME=str(root / 'data'),
                XDG_STATE_HOME=str(root / 'state'), XDG_CACHE_HOME=str(root / 'cache'))


def picture(command, wait, backend, name, kind='capture'):
    """Saves the app's own frame beside the package, where the workflow keeps it."""
    folder = os.environ.get('RUNNER_TEMP')
    if folder is None:
        return
    folder = Path(folder) / 'linux-dist' / 'pictures'
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / f'{backend}-{name}.png'
    path.unlink(missing_ok=True)
    command(f'{kind} {path}')
    size = wait(event='captured')['size']
    assert size and min(size) >= 200 and path.stat().st_size > 2000, (name, size)


def replay(exe, scanner, backend, root):
    env = isolated_env(root)
    home = Path(env['HOME'])
    profile = root / 'explicit-profile'
    default_cache = Path(env['XDG_STATE_HOME']) / 'token-monitor-rust' / 'tokscale'
    copy = Path(shutil.copy2(scanner, root / 'tokscale'))
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_codex(home, now - timedelta(days=1), 1)
    write_claude(home, now)
    month = 490 if now.day > 1 else 350
    with running(exe, profile, env, root / 'desktop.log', scanner=copy) as (command, wait):
        wait(event='desktop', backend=backend, visible=True)
        wait(event='render', tokens=350)
        wait(event='history', yesterday=140, month=month)
        picture(command, wait, backend, 'home')
        write_codex(home, now, 2, codex)
        command('refresh')
        wait(event='render', tokens=490)

        parked = copy.with_name('tokscale.disabled')
        copy.rename(parked)
        try:
            write_codex(home, now, 3, codex)
            command('refresh')
            # The total stays while nothing can count again.
            picture(command, wait, backend, 'home-without-scanner')
        finally:
            parked.rename(copy)
        command('refresh')
        wait(event='render', tokens=630)
        for page in ('sessions', 'tools', 'models', 'projects-today', 'activity', 'devices', 'trends',
                     'codex-limits', 'provider-status', 'subscriptions', 'plugins', 'settings-general',
                     'settings-main', 'settings-window', 'settings-tray', 'settings-appearance',
                     'settings-collection', 'settings-sync', 'settings-limits'):
            command(page)
            picture(command, wait, backend, page)
        command('dashboard-window')
        wait(event='separatedashboard', open=True, native=True)
        picture(command, wait, backend, 'dashboard', 'capture-dashboard')
        for page in ('subscriptions', 'trends'):
            command(f'dashboard-window-{page}')
            picture(command, wait, backend, f'dashboard-{page}', 'capture-dashboard')
        command('dashboard-window-close')

    assert (profile / 'tokscale').is_dir() and not default_cache.exists()
    with running(exe, None, env, root / 'restart.log') as (command, wait):
        wait(event='desktop', backend=backend, visible=True)
        wait(event='render', tokens=630)
    assert default_cache.is_dir()
    return {'backend': backend, 'today_first': 350, 'month_first': month, 'today_after_edits': 630,
            'every_page_drawn': True, 'separate_dashboard': True, 'restart_from_local_logs': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--backend', choices=['x11', 'wayland'], required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-linux-') as directory:
        result = replay(args.exe.resolve(strict=True), args.scanner.resolve(strict=True),
                        args.backend, Path(directory))
    print(json.dumps(result))


if __name__ == '__main__':
    main()
