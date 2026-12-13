"""Run isolated Windows shortcut sessions with generated usage logs."""

import argparse
from contextlib import closing, suppress
import json
import os
from pathlib import Path
from shutil import copyfile, copytree
import subprocess
import time

import psutil
import websocket

from windows_baseline import DevTools, port_for_run, read_json, roots_and_settings, send_command
from windows_model_pricing import fixture, settings
from windows_session_search import SCANNER_SHA, digest


def electron_state(url):
    for page in read_json(f'{url}/json/list'):
        if 'renderer/index.html' not in page['url'].replace('\\', '/'):
            continue
        with closing(DevTools(page['webSocketDebuggerUrl'])) as devtools:
            state = devtools.evaluate('''(async () => {
              const prefs = await window.tokenMonitor?.getSettings?.();
              const total = document.querySelector('#totalTokens')?.textContent?.trim();
              return {event:'javiswindow', hidden:document.hidden, focused:document.hasFocus(),
                      total, shortcut:prefs?.windowToggleShortcutStatus?.state ?? null};
            })()''')
        if state is not None:
            yield state


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=['rust', 'electron', 'rust-portable'])
    parser.add_argument('--profile', type=Path, required=True)
    parser.add_argument('--display-count', type=int, choices=[1, 2], required=True)
    parser.add_argument('--shortcut', default='Ctrl+Alt+F10')
    parser.add_argument('--start-in-tray', action='store_true')
    parser.add_argument('--exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    args = parser.parse_args()

    root = args.profile.resolve()
    work, env = roots_and_settings(root)
    rust = args.engine != 'electron'
    portable = args.engine == 'rust-portable'
    install = Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    assert digest(scanner) == SCANNER_SHA, 'Installed Tokscale differs from the pinned benchmark'
    if not (root / 'initialized').exists():
        fixture(root)
        settings(root, work, rust)
        if rust:
            (root / 'usage/shortcuts.json').write_text(json.dumps({'toggle': args.shortcut}), encoding='utf-8')
        else:
            prefs = work / 'settings.json'
            metadata = json.loads(prefs.read_text(encoding='utf-8'))
            metadata.update(
                windowToggleShortcut=args.shortcut.replace('Ctrl+', 'Control+'),
                showTrayIcon=True,
                trayMode=True,
            )
            prefs.write_text(json.dumps(metadata), encoding='utf-8')
        (root / 'initialized').touch()
    if rust:
        artifact = args.exe.resolve(strict=True)
        if portable:
            assert digest(artifact.with_name('tokscale.exe')) == SCANNER_SHA
            # Normal Windows launches use LOCALAPPDATA rather than the benchmark cache override.
            normal_root = root / 'local/TokenMonitorRust'
            state = normal_root / 'usage'
            state.mkdir(parents=True, exist_ok=True)
            for name in ('shortcuts.json', 'model-aliases.json'):
                if not (state / name).exists():
                    copyfile(root / 'usage' / name, state / name)
            if not (normal_root / 'tokscale/custom-pricing.json').exists():
                copytree(root / 'tokscale', normal_root / 'tokscale', dirs_exist_ok=True)
            command = [str(artifact), '--start-in-tray']
        else:
            command = [str(artifact), '--benchmark', '--scanner', str(scanner)]
            if args.start_in_tray:
                command.append('--start-in-tray')
    else:
        artifact = install / 'resources/app.asar'
        port = port_for_run()
        url = f'http://127.0.0.1:{port}'
        command = [
            str(install / 'Token Monitor.exe'), f'--user-data-dir={work}', '--no-first-run',
            '--remote-debugging-address=127.0.0.1', f'--remote-debugging-port={port}',
        ]
    with (root / 'events.jsonl').open('w', encoding='utf-8') as log, (root / 'diagnostics.log').open('w', encoding='utf-8') as err:
        def emit(record):
            print(json.dumps(record), file=log, flush=True)

        emit({'event':'identity', 'engine': args.engine, 'displays':args.display_count,
              'appSha256':digest(artifact), 'scannerSha256':SCANNER_SHA})
        process = subprocess.Popen(command, env=env, cwd=root, stdin=subprocess.PIPE,
                                   stdout=log if rust and not portable else err, stderr=err)
        try:
            next_read = 0.0
            previous = None
            until = time.monotonic() + 360
            while process.poll() is None and time.monotonic() < until:
                pending = root / 'commands.txt'
                if pending.exists():
                    commands = pending.read_text(encoding='utf-8').splitlines()
                    pending.unlink()
                    for entry in commands:
                        if entry == 'quit':
                            return
                        if entry.startswith('observed '):
                            emit({'event':'nativeObservation','label': entry.removeprefix('observed ')})
                        elif rust and not portable and entry in ('hide','show'):
                            send_command(process, entry)
                if not rust and next_read <= time.monotonic():
                    next_read = time.monotonic() + 0.35
                    with suppress(OSError, ValueError, websocket.WebSocketException):
                        state = list(electron_state(url))
                        if state != previous:
                            for item in state:
                                emit(item)
                            previous = state
                time.sleep(0.075)
        finally:
            if process.poll() is None:
                with suppress(OSError, subprocess.TimeoutExpired, ValueError, websocket.WebSocketException):
                    if rust and not portable:
                        send_command(process, 'quit')
                    elif not rust:
                        with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as devtools:
                            devtools.call('Browser.close')
                    else:
                        process.terminate()
                    process.wait(timeout=8)
                if process.poll() is None:
                    with suppress(psutil.NoSuchProcess):
                        for child in reversed(psutil.Process(process.pid).children(recursive=True)):
                            with suppress(psutil.NoSuchProcess):
                                child.terminate()
                    process.kill()
                    process.wait()


if __name__ == '__main__':
    main()
