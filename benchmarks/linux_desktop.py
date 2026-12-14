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
                XDG_CONFIG_HOME=str(root / 'config'), XDG_DATA_HOME=str(root / 'data'),
                XDG_STATE_HOME=str(root / 'state'), XDG_CACHE_HOME=str(root / 'cache'))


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
        opened = wait(backend=backend, page='Home', period='Today', tokens=350, stale=False)
        assert min(opened['size']) >= 280
        command('dashboard')
        wait(page='Dashboard', model_rows=2, period='Today', tokens=350)
        command('month')
        wait(page='Dashboard', period='This Month', tokens=month)
        command('all-time')
        wait(page='Dashboard', period='All Time', tokens=490)
        write_codex(home, now, 2, codex)
        command('refresh')
        wait(page='Dashboard', period='All Time', tokens=630)
        command('today')
        wait(page='Dashboard', period='Today', tokens=490)

        parked = copy.with_name('tokscale.disabled')
        copy.rename(parked)
        try:
            command('refresh')
            wait(page='Dashboard', tokens=490, stale=True)
        finally:
            parked.rename(copy)
        command('refresh')
        wait(page='Dashboard', tokens=490, stale=False)

    assert (profile / 'tokscale').is_dir() and not default_cache.exists()
    with running(exe, None, env, root / 'restart.log') as (command, wait):
        wait(backend=backend, page='Home', period='Today', tokens=490, stale=False)
        command('all-time')
        wait(page='Home', period='All Time', tokens=630)
    assert default_cache.is_dir()
    return {'backend': backend, 'today_first': 350, 'month_first': month, 'all_time_first': 490,
            'today_after_edit': 490, 'all_time_after_edit': 630, 'model_rows': 2,
            'retained_on_failure': True, 'restart_from_local_logs': True}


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
