"""Run a native desktop replay in an isolated profile."""

from contextlib import contextmanager, suppress
import json
import os
from queue import Empty, Queue
import signal
import subprocess
from threading import Thread
import time


def read_frames(process, frames):
    for line in process.stdout:
        if line.startswith('{'):
            frames.put(json.loads(line))
    frames.put(None)


def contains(actual, expected):
    if isinstance(expected, dict):
        return isinstance(actual, dict) and all(contains(actual.get(key), value) for key, value in expected.items())
    return actual == expected


@contextmanager
def running(exe, profile, env, log, *, scanner=None, stop_by_command=True):
    args = [str(exe), '--benchmark']
    if profile is not None:
        args.extend(('--profile', str(profile)))
    if scanner is not None:
        args.extend(('--scanner', str(scanner)))
    with log.open('w+', encoding='utf-8') as errors, subprocess.Popen(
            args,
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
                if contains(data, expected):
                    return data
                last = data
            raise TimeoutError(f'Expected frame fields {expected}, last frame was {last}')

        try:
            yield command, wait
            if stop_by_command:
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
