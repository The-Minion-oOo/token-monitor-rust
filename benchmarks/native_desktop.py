"""Run a native desktop replay in an isolated profile."""

from contextlib import contextmanager, suppress
import json
import os
from queue import Empty, Queue
import signal
import subprocess
from threading import Event, Thread
import time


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
        frames = Queue()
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
                if contains(data, expected):
                    return data
                last = data
            raise TimeoutError(f'Expected frame fields {expected}, last frame was {last}')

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
