"""Measure Home and Dashboard CPU after a new profile's first scans have finished."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import threading
import time

import psutil

from windows_baseline import roots_and_settings, send_command, write_fixture

QUIET_SECONDS = 10


def measure(exe, scanner, seconds):
    with tempfile.TemporaryDirectory(prefix='token-monitor-settled-') as folder:
        root = Path(folder) / 'profile'
        write_fixture(root, 'large')
        _, env = roots_and_settings(root)
        process = subprocess.Popen([str(exe), '--benchmark', '--scanner', str(scanner)], env=env, cwd=root,
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        threading.Thread(target=lambda: [None for _ in process.stdout], daemon=True).start()
        app = psutil.Process(process.pid)
        cpu = {}
        last_scan = time.perf_counter()

        def total():
            nonlocal last_scan
            children = app.children(recursive=True)
            if children:
                last_scan = time.perf_counter()
            for item in (app, *children):
                try:
                    used = item.cpu_times()
                    cpu[item.pid, item.create_time()] = used.user + used.system
                except psutil.Error:
                    pass
            return sum(cpu.values())

        def wait(duration):
            end = time.perf_counter() + duration
            while time.perf_counter() < end:
                total()
                time.sleep(min(0.25, max(0, end - time.perf_counter())))

        def settle():
            deadline = time.perf_counter() + 180
            while time.perf_counter() - last_scan < QUIET_SECONDS:
                if time.perf_counter() > deadline:
                    raise TimeoutError('The app kept scanning')
                wait(1)

        try:
            result = {}
            wait(5)
            for view, command in (('home', None), ('dashboard', 'dashboard-window')):
                if command:
                    send_command(process, command)
                    wait(5)
                settle()
                before, start = total(), time.perf_counter()
                wait(seconds)
                used = total() - before
                result[view] = {'cpu_s_per_minute': round(60 * used / (time.perf_counter() - start), 3),
                                'scanned': last_scan > start}
            send_command(process, 'quit')
            assert process.wait(timeout=12) == 0
            return result
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('exe', type=Path, nargs='+')
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--seconds', type=int, default=50)
    parser.add_argument('--runs', type=int, default=2)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    runs = []
    for _ in range(args.runs):
        for exe in args.exe:
            with exe.open('rb') as file:
                digest = hashlib.file_digest(file, 'sha256').hexdigest()
            runs.append({'app_exe_sha256': digest, **measure(
                exe.resolve(strict=True), args.scanner.resolve(strict=True), args.seconds)})
            print(runs[-1], flush=True)
    args.output.write_text(json.dumps({'seconds': args.seconds, 'runs': runs}, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
