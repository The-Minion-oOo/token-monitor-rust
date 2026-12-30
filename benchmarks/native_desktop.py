"""Run a native desktop replay in an isolated profile."""

from contextlib import contextmanager, suppress
from datetime import datetime, timezone
import json
import os
from pathlib import Path
from queue import Empty, Queue
import signal
import subprocess
import sys
from threading import Event, Thread
import time

from headless_agent import write_claude, write_codex


PAGES = ('sessions', 'tools', 'models', 'projects-today', 'activity', 'devices', 'trends', 'codex-limits',
         'provider-status', 'subscriptions', 'plugins', 'settings-general', 'settings-main', 'settings-window',
         'settings-tray', 'settings-appearance', 'settings-collection', 'settings-sync', 'settings-limits')


def pictures():
    """The folder beside the package that the workflow keeps, or nothing outside of one."""
    folder = os.environ.get('RUNNER_TEMP')
    if folder is None:
        return None
    folder = Path(folder) / ('macos' if sys.platform == 'darwin' else 'linux-dist') / 'pictures'
    folder.mkdir(parents=True, exist_ok=True)
    return folder


def picture(command, wait, name, kind='capture'):
    """Saves the app's own frame."""
    folder = pictures()
    if folder is None:
        return
    path = folder / f'{name}.png'
    path.unlink(missing_ok=True)
    command(f'{kind} {path}')
    size = wait(event='captured')['size']
    assert size and min(size) >= 200 and path.stat().st_size > 2000, (name, size)


def every_page(command, wait, prefix):
    """Draws every page and the separate Dashboard."""
    for page in PAGES:
        command(page)
        picture(command, wait, prefix + page)
    command('dashboard-window')
    wait(event='separatedashboard', open=True, native=True)
    picture(command, wait, prefix + 'dashboard', 'capture-dashboard')
    for page in ('subscriptions', 'trends'):
        command(f'dashboard-window-{page}')
        picture(command, wait, f'{prefix}dashboard-{page}', 'capture-dashboard')
    command('dashboard-window-close')


def isolated_usage_profile(root):
    home = root / 'home'
    if os.name == 'nt':
        system_keys = {'PATH', 'PATHEXT', 'WINDIR', 'SYSTEMROOT', 'COMSPEC', 'SYSTEMDRIVE',
                       'PROCESSOR_ARCHITECTURE', 'NUMBER_OF_PROCESSORS'}
        env = {key: value for key, value in os.environ.items() if key.upper() in system_keys}
    else:
        env = dict(os.environ)
    env.update({key: str(value) for key, value in {
        'HOME': home, 'USERPROFILE': home, 'CFFIXED_USER_HOME': home,
        'APPDATA': root / 'roaming', 'LOCALAPPDATA': root / 'local',
        'CODEX_HOME': home / '.codex', 'CLAUDE_CONFIG_DIR': home / '.claude',
        'XDG_CONFIG_HOME': root / 'config', 'XDG_STATE_HOME': root / 'state',
        'XDG_CACHE_HOME': root / 'cache', 'XDG_DATA_HOME': root / 'data',
        'TOKSCALE_CONFIG_DIR': root / 'tokscale', 'REASONIX_STATE_HOME': root / 'reasonix',
        'TEMP': root / 'temp', 'TMP': root / 'temp', 'TMPDIR': root / 'temp',
        'TOKSCALE_PRICING_CACHE_ONLY': '1', 'TZ': 'UTC',
    }.items()})
    (root / 'temp').mkdir()
    if os.name == 'nt':
        # Avoid native Zed discovery and keep generated reads inside this profile.
        zed = root / 'data' / 'zed' / 'threads' / 'threads.db'
        zed.parent.mkdir(parents=True)
        zed.touch()
    directory = root / 'usage'
    directory.mkdir()
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)
    return directory, env, now, codex


def read_frames(process, frames, forbidden, leak):
    for line in process.stdout:
        if any(value in line for value in forbidden):
            leak.set()
            continue
        if line.startswith('{'):
            frames.put(json.loads(line))
    frames.put(None)


def contains(actual, expected):
    if isinstance(expected, dict):
        return isinstance(actual, dict) and all(contains(actual.get(key), value) for key, value in expected.items())
    return actual == expected


@contextmanager
def running(exe, profile, env, log, *, launch_args=(), scanner=None, stop_by_command=True, forbidden=()):
    args = [str(exe), *launch_args, '--benchmark']
    if profile is not None:
        args.extend(('--profile', str(profile)))
    if scanner is not None:
        args.extend(('--scanner', str(scanner)))
    with log.open('w+', encoding='utf-8') as errors, subprocess.Popen(
            args,
            env=env, text=True, encoding='utf-8', stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors,
            start_new_session=os.name != 'nt') as process:
        frames, seen = Queue(), {}
        leak = Event()
        reader = Thread(target=read_frames, args=(process, frames, forbidden, leak), daemon=True)
        reader.start()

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
                    diagnostic = errors.read()[-2000:]
                    for value in forbidden:
                        diagnostic = diagnostic.replace(value, '[redacted]')
                    raise RuntimeError(f'The native app exited early. {diagnostic}')
                seen[data.get('event')] = data
                if contains(data, expected):
                    return data
                last = data
            raise TimeoutError(f'Expected frame fields {expected}, last frame was {last}')

        def wait_all(*expected):
            """Waits for several frames that can come in any order."""
            missing, before = list(expected), []
            deadline = time.monotonic() + 55
            while missing:
                try:
                    data = frames.get(timeout=max(0, deadline - time.monotonic()))
                except Empty:
                    raise TimeoutError(f'Missing frames {missing}, the last ones were {before[-3:]}') from None
                assert data is not None, 'The native app exited early.'
                missing = [fields for fields in missing if not contains(data, fields)]
                seen[data.get('event')] = data
                before.append(data)

        def wait_state(event, **expected):
            """Like `wait` for an event that only comes after a change, which can be here already."""
            known = seen.get(event)
            return known if known and contains(known, expected) else wait(event=event, **expected)

        wait.all, wait.state = wait_all, wait_state
        try:
            yield command, wait
            if stop_by_command:
                command('quit')
            assert process.wait(timeout=12) == 0
            if forbidden:
                reader.join(timeout=2)
                errors.seek(0)
                diagnostic = errors.read()
                assert not leak.is_set() and not any(value in diagnostic for value in forbidden), 'Private value in desktop output'
        finally:
            if process.poll() is None:
                try:
                    command('quit')
                    process.wait(timeout=2)
                except (BrokenPipeError, subprocess.TimeoutExpired):
                    with suppress(ProcessLookupError):
                        if os.name == 'nt':
                            process.kill()
                        else:
                            os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=5)
