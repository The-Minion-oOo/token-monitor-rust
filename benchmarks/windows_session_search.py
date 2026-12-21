"""Replay session searches in the released Electron app and the Rust Windows build."""

import argparse
from contextlib import closing, suppress
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from urllib.parse import urlsplit

import psutil
import websocket

from windows_baseline import (APP_PAGE, DevTools, RenderEvents, port_for_run, read_json,
                              repeat_until, roots_and_settings, send_command, wait_total, write_fixture)


SCANNER_SHA = '050ef2bd36af86adc7c135c909bbde3b3a0a1026a43ed3c0acabaf23b2c78b37'
MATCHES_PER_TOOL = 1580
MISS = 'unmatched-session-74d3'
QUERIES = [(MISS, 0), ('sonnet', MATCHES_PER_TOOL),
           (MISS, 0), ('5.4', MATCHES_PER_TOOL)] * 3


def digest(path):
    with path.open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def collect_searches(search):
    opened = search('5.4', MATCHES_PER_TOOL, first=True)
    queries = [{'query': query, 'matches': expected, 'ms': search(query, expected)}
               for query, expected in QUERIES]
    return {'open_to_filtered_ms': opened, 'matches_on_open': MATCHES_PER_TOOL, 'queries': queries}


def rust_search(process, total):
    events = RenderEvents(process)
    events.wait(0, render={'tokens': total})

    def search(query, expected, first=False):
        start = time.perf_counter()
        send_command(process, f'search {query}')
        ready = events.wait(start, sessions={'matches': expected})['sessions']
        return round((ready - start) * 1000, 2)

    result = collect_searches(search)
    send_command(process, 'quit')
    process.wait(timeout=10)
    return result


def electron_search(process, port, total):
    url = f'http://127.0.0.1:{port}'
    observed = []

    def app_renderer():
        try:
            pages = read_json(f'{url}/json/list')
        except (OSError, ValueError):
            return None
        observed[:] = [urlsplit(page['url']).path.replace('\\', '/') for page in pages]
        return next((page['webSocketDebuggerUrl'] for page, path in zip(pages, observed)
                     if path.endswith(APP_PAGE)), None)

    try:
        renderer = repeat_until(app_renderer, 'Javis widget', process)
    except TimeoutError as error:
        raise TimeoutError(f'{error}, renderer files observed: {[Path(path).name for path in observed]}') from error
    with closing(DevTools(renderer)) as window:
        repeat_until(lambda: window.evaluate('Boolean(window.tokenMonitor?.getSettings)') or None,
                     'renderer preload', process)
        profile_id = window.evaluate('window.tokenMonitor.getSettings().then(settings => settings.deviceId)')
        if profile_id != 'benchmark-windows':
            raise RuntimeError('The app did not pick up the isolated benchmark profile')
        wait_total(window, 'totalTokens', total, process)

        def search(query, expected, first=False):
            start = time.perf_counter()
            if first:
                window.evaluate('''(() => {
                    document.querySelector('button[data-period="allTime"]').click();
                    document.querySelector('#viewSwitcher .view-switcher-disclosure').click();
                    document.querySelector('#viewSwitcherMenu [data-view="session"]').click();
                    document.getElementById('sessionSearchToggle').click();
                })()''')
            window.evaluate(f'''(() => {{
                const field = document.getElementById('sessionSearchInput');
                if (!field.getClientRects().length) throw Error('Session search is not visible');
                field.value = {json.dumps(query)};
                field.dispatchEvent(new Event('input', {{bubbles:true}}));
            }})()''')
            last = ''

            def result_count():
                nonlocal last
                last = window.evaluate("document.getElementById('sessionSearchStatus').textContent")
                count = re.search(r'\d[\d,]*', last or '')
                return time.perf_counter() if count and int(count[0].replace(',', '')) == expected else None

            try:
                ready = repeat_until(result_count, f'{query} shows {expected} rows', process, timeout=45)
            except TimeoutError as error:
                raise TimeoutError(f'{error}, last status {last!r}') from error
            return round((ready - start) * 1000, 2)

        result = collect_searches(search)
    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    process.wait(timeout=12)
    return result


def run(engine, exe, scanner, root):
    *_, expected = write_fixture(root, 'large')
    profile, env = roots_and_settings(root)
    if engine == 'electron':
        port = port_for_run()
        command = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
                   '--remote-debugging-address=127.0.0.1', '--no-first-run',
                   '--disable-backgrounding-occluded-windows']
    else:
        command = [str(exe), '--benchmark', '--scanner', str(scanner)]

    with (root / 'app.log').open('wb') as log:
        process = subprocess.Popen(command, env=env, cwd=root, stderr=log,
                                   stdin=subprocess.PIPE if engine == 'rust' else subprocess.DEVNULL,
                                   stdout=subprocess.PIPE if engine == 'rust' else log)
        try:
            return (rust_search(process, expected) if engine == 'rust'
                    else electron_search(process, port, expected))
        finally:
            if process.poll() is None:
                with suppress(psutil.NoSuchProcess):
                    for child in reversed(psutil.Process(process.pid).children(recursive=True)):
                        with suppress(psutil.NoSuchProcess):
                            child.terminate()
                process.kill()
                process.wait(timeout=10)
            if process.stdin:
                process.stdin.close()
            if process.stdout:
                process.stdout.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--reference-install', type=Path)
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--runs', type=int, default=3)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error('--runs must be positive')

    install = args.reference_install or Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != args.scanner_sha256:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    exe = install / 'Token Monitor.exe' if args.engine == 'electron' else args.rust_exe.resolve(strict=True)
    result = {'engine': args.engine, 'sessions': 2 * MATCHES_PER_TOOL, 'scannerSha256': scanner_sha,
              'exeSha256': digest(exe), 'runs': []}
    if args.engine == 'electron':
        result['appAsarSha256'] = digest(install / 'resources/app.asar')
    for _ in range(args.runs):
        with tempfile.TemporaryDirectory(prefix='token-monitor-session-search-') as folder:
            result['runs'].append(run(args.engine, exe, scanner, Path(folder)))
        args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
        print(json.dumps(result['runs'][-1]), flush=True)


if __name__ == '__main__':
    main()
