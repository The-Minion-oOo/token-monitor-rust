"""Verify that a portable Windows upgrade preserves history after its source disappears."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timedelta
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import uuid
from zipfile import ZipFile

from windows_baseline import (
    RenderEvents, claude_turn, json_lines, roots_and_settings, send_command, write_fixture,
)


def digest(path):
    with path.open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def extract(archive, destination):
    # Only these two known files are necessary to run the packaged desktop build.
    with ZipFile(archive) as bundle:
        for filename in ('token-monitor-rust.exe', 'tokscale.exe'):
            bundle.extract(filename, destination)
    return destination / 'token-monitor-rust.exe'


@contextmanager
def app(exe, env, root):
    with subprocess.Popen([exe, '--benchmark'], cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as process:
        events = RenderEvents(process)
        try:
            yield events
        finally:
            send_command(process, 'quit')
            try:
                status = process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                process.kill()
                raise
            if status != 0:
                raise RuntimeError(f'App exited with status {status}')


def capture(events, stamp, today, yesterday=210):
    values = {'yesterday': yesterday, 'month': today + (yesterday if stamp.day > 1 else 0),
              'last30': today + yesterday}
    events.wait(0, render={'tokens': today}, history=values)
    return {'today': today, **values}


def verify(first, second):
    with tempfile.TemporaryDirectory(prefix='Token Monitor Upgrade ') as working:
        root = Path(working)
        old = extract(first, root / 'previous preview')
        new = extract(second, root / 'new preview')
        _, env = roots_and_settings(root)
        # Use the production cache and archive locations under an isolated LOCALAPPDATA.
        seed = Path(env.pop('TOKSCALE_CONFIG_DIR'))
        cache = Path(env['LOCALAPPDATA']) / 'TokenMonitorRust' / 'tokscale'
        cache.parent.mkdir(parents=True)
        seed.rename(cache)
        _, active, session, _ = write_fixture(root, 'small')
        now = datetime.now().astimezone()
        yesterday = now - timedelta(days=1)
        old_session = str(uuid.uuid4())
        old_source = active.with_name(f'{old_session}.jsonl')
        json_lines(old_source, [claude_turn(yesterday, old_session, 1)])
        with app(old, env, root) as events:
            before = capture(events, now, 350)
        archive = cache.with_name('usage')
        if not any(path.is_file() and path.stat().st_size for path in archive.rglob('*')):
            raise RuntimeError('First preview did not persist app usage data')
        old_source.rename(root / 'retired-session.jsonl')
        cache.rename(root / 'retired-scanner-cache')
        json_lines(active, [claude_turn(now, session, 2)], 'a')
        with app(new, env, root) as events:
            after = capture(events, now, 560)
        # Negative control: same source roots, now without either persisted data store.
        archive.rename(root / 'retired-app-archive')
        cache.rename(root / 'next-scanner-cache')
        with app(new, env, root) as events:
            control = capture(events, now, 560, yesterday=0)
        if datetime.now().date() != now.date():
            raise RuntimeError('Local calendar date changed during this test')
        return {'previous_zip_sha256': digest(first), 'next_zip_sha256': digest(second),
                'previous_exe_sha256': digest(old), 'next_exe_sha256': digest(new),
                'previous_scanner_sha256': digest(old.with_name('tokscale.exe')),
                'next_scanner_sha256': digest(new.with_name('tokscale.exe')),
                'previous_preview_tokens': before, 'next_preview_tokens': after,
                'clean_profile_control_tokens': control}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('previous_zip', type=Path)
    parser.add_argument('next_zip', type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.previous_zip, args.next_zip), indent=2))
