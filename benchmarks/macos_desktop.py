"""Check the native app bundle against isolated Codex and Claude Code logs."""

import argparse
from contextlib import suppress
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
from queue import Empty, Queue
import shutil
import signal
import subprocess
import tempfile
from threading import Thread
import time

from headless_agent import write_claude, write_codex


def read_frames(process, frames):
    for line in process.stdout:
        if line.startswith('{'):
            frames.put(json.loads(line))
    frames.put(None)


def replay(bundle, root):
    bundle = Path(shutil.copytree(bundle, root / 'Token Monitor Rust.app', symlinks=True))
    exe = bundle / 'Contents/MacOS/token-monitor-rust'
    scanner = bundle / 'Contents/Resources/tokscale'
    home = root / 'home'
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)
    write_codex(home, now - timedelta(days=1), 1)
    month_extra = 140 if now.day > 1 else 0
    env = dict(os.environ, HOME=str(home), CFFIXED_USER_HOME=str(home), TZ='UTC',
               CODEX_HOME=str(home / '.codex'), CLAUDE_CONFIG_DIR=str(home / '.claude'))
    with (root / 'app.log').open('w+', encoding='utf-8') as errors, subprocess.Popen(
            [str(exe), '--benchmark', '--profile', str(root / 'profile')],
            env=env, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors,
            start_new_session=True) as process:
        frames = Queue()
        Thread(target=read_frames, args=(process, frames), daemon=True).start()

        def command(value):
            process.stdin.write(value + '\n')
            process.stdin.flush()

        def wait(**expected):
            deadline = time.monotonic() + 55
            last = None
            while time.monotonic() < deadline:
                try:
                    data = frames.get(timeout=max(0, deadline - time.monotonic()))
                except Empty:
                    break
                if data is None:
                    errors.seek(0)
                    raise RuntimeError(f'The native app exited early. {errors.read()[-2000:]}')
                if all(data.get(key) == value for key, value in expected.items()):
                    return data
                last = data
            raise TimeoutError(f'Expected frame fields {expected}, last frame was {last}')

        try:
            initial = wait(page='Home', period='Today', tokens=350, visible=True, menu=True, stale=False)
            assert 0 < initial['cost'] < 0.01
            command('dashboard')
            wait(page='Dashboard', period='Today', tokens=350, visible=True, menu=True)
            command('month')
            month = wait(page='Dashboard', period='This Month', tokens=350 + month_extra)
            command('all-time')
            wait(page='Dashboard', period='All Time', tokens=490)
            command('toggle')
            wait(visible=False, tokens=490)
            write_codex(home, now, 2, codex)
            command('refresh')
            wait(visible=False, tokens=630, stale=False)
            command('home')
            wait(page='Home', visible=True, period='All Time', tokens=630)

            parked = scanner.with_name('tokscale.disabled')
            scanner.rename(parked)
            try:
                command('refresh')
                wait(page='Home', visible=True, tokens=630, stale=True)
            finally:
                parked.rename(scanner)
            command('today')
            wait(page='Home', visible=True, period='Today', tokens=490, stale=True)
            command('refresh')
            wait(page='Home', visible=True, period='Today', tokens=490, stale=False)
            command('quit')
            assert process.wait(timeout=12) == 0
        finally:
            if process.poll() is None:
                try:
                    command('quit')
                    process.wait(timeout=2)
                except (BrokenPipeError, subprocess.TimeoutExpired):
                    with suppress(ProcessLookupError):
                        os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=5)
    return {'today_first': initial['tokens'], 'month_first': month['tokens'], 'lifetime_first': 490,
            'today_after_edit': 490, 'lifetime_after_edit': 630, 'menu_created': True,
            'hidden_refresh': True, 'retained_on_failure': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    bundle = args.bundle.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-macos-') as directory:
        result = replay(bundle, Path(directory))
    print(json.dumps(result))


if __name__ == '__main__':
    main()
