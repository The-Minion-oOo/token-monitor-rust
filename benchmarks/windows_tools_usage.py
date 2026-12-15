"""Compare the Windows Tools view with generated Codex and Claude Code usage."""

import argparse
from contextlib import closing, suppress
import json
import math
import os
from pathlib import Path
from queue import Empty
import tempfile
import time
from urllib.parse import urlsplit

import websocket

from windows_activity import run_app
from windows_baseline import (APP_PAGE, DevTools, RenderEvents, port_for_run, read_json,
                              repeat_until, roots_and_settings, send_command)
from windows_model_pricing import CLAUDE, CODEX, NAMES, fixture, settings
from windows_session_search import SCANNER_SHA, digest


def compare(rows):
    expected = [('claude', 260, 0.00176, NAMES[CLAUDE]), ('codex', 140, 0.00124, NAMES[CODEX])]
    if len(rows) != len(expected):
        raise ValueError(f'Expected two Tools rows: {rows}')
    total_tokens = sum(row['tokens'] for row in rows)
    for row, (tool, tokens, cost, model) in zip(rows, expected):
        if (row['tool'], row['tokens'], row['unpriced'], row['models']) != (tool, tokens, 0, [[model, tokens]]):
            raise ValueError(f'Tool or model totals differ from the fixture: {row}')
        if not math.isclose(row['cost'], cost, rel_tol=0, abs_tol=1e-9):
            raise ValueError(f'Tool cost differs from the fixture: {row}')
        row['sharePercent'] = 100 * tokens / total_tokens
    return rows


def rust_rows(process):
    events = RenderEvents(process)
    events.wait(0, render={'tokens': 400})
    send_command(process, 'tools')
    deadline = time.monotonic() + 35
    rows = None
    while time.monotonic() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.monotonic()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        _, event = item
        if event['event'] == 'toolusage' and event['period'] == 'today':
            rows = event['rows']
            if len(rows) == 2 and all(row['cost'] is not None for row in rows):
                result = compare(rows)
                send_command(process, 'quit')
                if process.wait(timeout=12) != 0:
                    raise RuntimeError('Rust did not close cleanly')
                return result
    raise TimeoutError(f'Expected priced Day tool rows. Last rows: {rows}')


def javis_rows(process, url):
    def target():
        with suppress(OSError, ValueError):
            return next((page['webSocketDebuggerUrl'] for page in read_json(f'{url}/json/list')
                         if urlsplit(page['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)

    with closing(DevTools(repeat_until(target, 'Javis widget', process))) as renderer:
        def rows():
            result = renderer.evaluate('''(() => {
                if (typeof toolRowsForPeriod !== 'function' || state.breakdown !== 'tool') return null;
                if (state.settings?.deviceId !== 'benchmark-windows') return null;
                const today = state.stats?.periods?.today;
                if (today?.totalTokens !== 400) return null;
                return toolRowsForPeriod(today).map(row => ({
                    tool: row.key, tokens: row.value, cost: row.cost, unpriced: row.unpricedTokens || 0,
                    models: row.modelRows.map(model => [model.key, model.value])
                }));
            })()''')
            return result if result and all(row['cost'] > 0 for row in result) else None

        matched = compare(repeat_until(rows, 'Javis Day tool rows', process))
    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    if process.wait(timeout=12) != 0:
        raise RuntimeError('Javis did not close cleanly')
    return matched


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--reference-install', type=Path)
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    install = args.reference_install or Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != args.scanner_sha256:
        raise RuntimeError('Tokscale differs from the pinned Windows baseline')
    rust = args.engine == 'rust'
    with tempfile.TemporaryDirectory(prefix='token-monitor-tools-') as folder:
        root = Path(folder)
        fixture(root)
        profile, env = roots_and_settings(root)
        settings(root, profile, rust)
        if rust:
            artifact = args.rust_exe.resolve(strict=True)
            launch = [str(artifact), '--benchmark', '--scanner', str(scanner)]
            rows = run_app(root, env, launch, rust_rows, True)
        else:
            saved = profile / 'settings.json'
            prefs = json.loads(saved.read_text(encoding='utf-8'))
            prefs['lastViewState']['breakdown'] = 'tool'
            saved.write_text(json.dumps(prefs), encoding='utf-8')
            port = port_for_run()
            artifact = install / 'resources/app.asar'
            launch = [str(install / 'Token Monitor.exe'), f'--user-data-dir={profile}',
                      '--no-first-run', f'--remote-debugging-port={port}', '--remote-debugging-address=127.0.0.1']
            rows = run_app(root, env, launch, lambda process: javis_rows(process, f'http://127.0.0.1:{port}'), False)
    result = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact), 'rows': rows}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result))


if __name__ == '__main__':
    main()
