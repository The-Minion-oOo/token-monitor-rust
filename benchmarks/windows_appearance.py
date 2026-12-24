"""Compare saved Windows appearance and tool rows using generated usage."""

import argparse
from contextlib import closing, suppress
import json
import math
import os
from pathlib import Path
from queue import Empty
import secrets
import tempfile
import time
from urllib.parse import urlsplit

import websocket

from windows_activity import run_app
from windows_baseline import (
    APP_PAGE, DevTools, RenderEvents, port_for_run, read_json, repeat_until,
    roots_and_settings, send_command,
)
from windows_exports import await_export
from windows_model_pricing import fixture, periods, settings
from windows_session_search import SCANNER_SHA, digest


def rust_render(process, events, tools, *, dark, size, zoom=None):
    deadline = time.monotonic() + 35
    last = None
    while process.poll() is None and time.monotonic() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.monotonic()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        _, event = item
        if event['event'] == 'appearance':
            last = event
            if ((event['total'], event['tools'], event['text_size']) == (400, tools, size)
                    and (dark is None or event['dark'] == dark)
                    and (zoom is None or event.get('zoom') == zoom)):
                return event
    raise TimeoutError(f'Expected {tools} in the Windows usage summary. Last render: {last}')


def check_rust(root, env, command, port, secret, check_zoom=False):
    profile = root / 'usage/appearance.json'

    def launch(tools, *, dark, size, zoom=100, verify_full_data=False):
        def collect(process):
            events = RenderEvents(process)
            result = rust_render(process, events, tools, dark=dark, size=size,
                                 zoom=zoom if check_zoom else None)
            if verify_full_data:
                destination = root / 'appearance-today.json'
                await_export(process, events, 'today', 'json', destination)
                rows = json.loads(destination.read_text(encoding='utf-8'))['rows']
                assert rows[0]['tokens'] == 400
                assert {row['tool']: row['tokens'] for row in rows if row['dimension'] == 'tool'} == {
                    'codex': 140, 'claude': 260,
                }

                def hub_usage():
                    today = periods(port, secret).get('today', {})
                    if today.get('totalTokens') == 400 and today.get('clients') == {'codex': 140, 'claude': 260}:
                        return today['clients']

                result['hubTools'] = repeat_until(hub_usage, 'complete Hub totals', process)
                result['exportTotal'] = rows[0]['tokens']
            send_command(process, 'quit')
            assert process.wait(timeout=12) == 0
            return result
        return run_app(root, env, command, collect, True)

    # The default follows Windows, so either theme is correct here.
    standard = launch(['codex', 'claude'], dark=None, size='standard')
    preference = {'theme': 'light', 'textSize': 'largest',
                  'toolRows': {'order': ['claude', 'codex'], 'hidden': [False, False]}}
    zoom = 125 if check_zoom else 100
    if check_zoom:
        preference['zoom'] = zoom

    def write(settings):
        profile.write_text(json.dumps(settings), encoding='utf-8')
        # The tool list copies the earlier rows only while it has no file of its own.
        profile.with_name('tool-list.json').unlink(missing_ok=True)

    write(preference)
    reordered = launch(['claude', 'codex'], dark=False, size='largest', zoom=zoom)
    assert launch(['claude', 'codex'], dark=False, size='largest', zoom=zoom) == reordered
    preference['toolRows']['hidden'] = [False, True]
    write(preference)
    hidden_codex = launch(['claude'], dark=False, size='largest', zoom=zoom, verify_full_data=True)
    preference['toolRows']['hidden'] = [True, True]
    write(preference)
    hidden_both = launch([], dark=False, size='largest', zoom=zoom)
    write({'theme': 'dark', 'toolRows': {'order': ['claude', 'claude'], 'hidden': [True, True]}})
    launch(['codex', 'claude'], dark=True, size='standard')
    return {'default': standard, 'reordered': reordered, 'sameAfterRestart': True,
            'hiddenCodex': hidden_codex, 'hiddenBoth': hidden_both, 'invalidOrderUsesDefaults': True}


def check_javis(root, env, command, url, check_zoom=False):
    def launch(change):
        def collect(process):
            def target():
                with suppress(OSError, ValueError):
                    return next((page['webSocketDebuggerUrl'] for page in read_json(f'{url}/json/list')
                                 if urlsplit(page['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)
            socket = repeat_until(target, 'Javis renderer', process)
            expression = '''(() => {
              if (typeof toolRowsForPeriod !== 'function' || !state.stats?.periods?.today) return null;
              const today = state.stats.periods.today;
              return {total: today.totalTokens, clients: today.clients,
                tools: toolRowsForPeriod(today).map(row => row.key),
                theme: state.settings?.themeBase, background: resolvedThemeColor('bg'),
                scale: Number(document.documentElement.style.getPropertyValue('--ui-text-scale')),
                zoom: Number(state.settings?.zoomFactor ?? 1), deviceScale: window.devicePixelRatio};
            })()'''
            with closing(DevTools(socket)) as renderer:
                def observe(expected=None, zoom=None):
                    def matching():
                        result = renderer.evaluate(expression)
                        if (result and result.get('total') == 400
                                and (expected is None or result['tools'] == expected)
                                and (zoom is None or (result['zoom'] == zoom and math.isclose(
                                    result['deviceScale'], initial['deviceScale'] * zoom / initial['zoom'],
                                    abs_tol=0.01)))):
                            return result
                    return repeat_until(matching, 'Javis usage rows', process)
                initial = observe()
                if change:
                    renderer.evaluate("selectThemePreset('light')")
                    renderer.evaluate("saveSettings({textSize:'largest',clientDisplayOrder:'codex,claude',hiddenClients:''})")
                    ordered = observe(['codex', 'claude'])
                    if check_zoom:
                        renderer.evaluate("saveSettings({clientDisplayOrder:'claude,codex',hiddenClients:'codex',zoomFactor:1.25})")
                    else:
                        renderer.evaluate("saveSettings({clientDisplayOrder:'claude,codex',hiddenClients:'codex'})")
                    selected = observe(['claude'], 1.25 if check_zoom else None)
                    assert selected['theme'] == 'light' and selected['scale'] == 1.2 and selected['background'] != initial['background']
                    result = {'ordered': ordered, 'hiddenCodex': selected}
                else:
                    result = initial
            with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
                with suppress(OSError, websocket.WebSocketException):
                    browser.call('Browser.close')
            process.wait(timeout=12)
            return result
        return run_app(root, env, command, collect, False)
    changed = launch(True)
    reopened = launch(False)
    assert changed['hiddenCodex'] == reopened and reopened['clients'] == {'codex': 140, 'claude': 260}
    return {**changed, 'sameAfterRestart': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--reference-install', type=Path)
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--check-zoom', action='store_true')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    install = args.reference_install or Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != args.scanner_sha256:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    rust = args.engine == 'rust'
    with tempfile.TemporaryDirectory(prefix='token-monitor-appearance-') as folder:
        root = Path(folder)
        fixture(root)
        profile, env = roots_and_settings(root)
        settings(root, profile, rust)
        port = port_for_run()
        if rust:
            artifact = args.rust_exe.resolve(strict=True)
            secret = secrets.token_urlsafe(32)
            env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
            command = [str(artifact), '--benchmark', '--scanner', str(scanner), '--hub',
                       '--hub-bind', f'127.0.0.1:{port}']
            outcome = check_rust(root, env, command, port, secret, args.check_zoom)
        else:
            artifact = install / 'resources/app.asar'
            command = [str(install / 'Token Monitor.exe'), f'--user-data-dir={profile}', '--no-first-run',
                       f'--remote-debugging-port={port}', '--remote-debugging-address=127.0.0.1']
            outcome = check_javis(root, env, command, f'http://127.0.0.1:{port}', args.check_zoom)
    result = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact), **outcome}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result), flush=True)


if __name__ == '__main__':
    main()
