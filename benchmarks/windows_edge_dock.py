"""Replay Edge Dock placement and usage on the active Windows displays."""

import argparse
from contextlib import closing, suppress
import json
import os
from pathlib import Path
from queue import Empty
import tempfile
import time
from urllib.parse import parse_qs, urlsplit

import websocket

from windows_activity import run_app
from windows_baseline import (
    DevTools, RenderEvents, port_for_run, read_json, repeat_until,
    roots_and_settings, send_command,
)
from windows_model_pricing import fixture, settings
from windows_scheduled_exports import append_turn
from windows_session_search import SCANNER_SHA, digest
from windows_tray_readouts import write_quota


def wait_event(process, events, name, check):
    deadline = time.monotonic() + 35
    found = None
    while process.poll() is None and time.monotonic() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.monotonic()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        _, event = item
        if name is None or event['event'] == name:
            found = event
            if check(event):
                return event
    raise TimeoutError(f'{name}: last event was {found}')


def verify_placement(event, count, edge, primary, auto_hide):
    assert event['displays'] == count and event['primary'] == primary, event
    assert event['edge'].lower() == edge and event['focus_preserved'] and event['card'] is None, event
    x, y, width, height = event['bounds']
    left, top, work_width, work_height = event['work_area']
    dpi = event['dpi']
    assert dpi > 0 and width == min(work_width, ((6 if auto_hide else 64) * dpi + 48) // 96)
    rail_height = min(work_height, (174 * dpi + 48) // 96)
    assert height == (min(rail_height, (72 * dpi + 48) // 96) if auto_hide else rail_height)
    margin = min((8 * dpi + 48) // 96, (work_height - rail_height) // 2)
    rail_top = top + margin + ((work_height - rail_height - 2 * margin) * 3 + 5) // 10
    assert y == rail_top + (rail_height - height + 1) // 2
    if edge == 'left':
        assert x == left, event
    else:
        assert x + width == left + work_width, event


def by_item(event):
    # Readouts follow the rail order.
    rows = [dict(zip(event['order'], event[name])) for name in ('rail', 'cards')]
    return [[values.get(item) for item in ('Today', 'Sessions', 'Quota')] for values in rows]


def check_rust(root, command, displays, secondary, check_order):
    cases = [('left', None, True, True), ('right', None, True, False)]
    if displays > 1:
        cases.extend([('left', secondary, False, True), ('right', secondary, False, False)])
    else:
        cases.append(('right', secondary, True, True))

    def launch(edged, selected, primary, auto_hide, prior, order):
        def collect(process):
            events = RenderEvents(process)
            initial = {}

            def initial_state(item):
                name = item['event']
                if name == 'dockreadouts':
                    rail, cards = by_item(item)
                    if rail == ['400', '2', '65%'] and len(cards[0]) == 4:
                        initial[name] = item
                elif name == 'dockplacement':
                    initial[name] = item
                return len(initial) == 2

            wait_event(process, events, None, initial_state)
            placed, readings = initial['dockplacement'], initial['dockreadouts']
            verify_placement(placed, displays, edged, primary, auto_hide)
            cards = by_item(readings)[1]
            assert cards[0] == ['400 tokens', 'Codex · 140 tokens', 'Claude Code · 260 tokens', '$0.0030']
            assert [row.split(' · resets ')[0] for row in cards[2]] == ['5h 65% left', '7d 80% left'] and len(cards[1]) == 2
            if check_order:
                assert readings['order'] == order, readings
            mark = time.perf_counter()
            send_command(process, 'hide')
            events.wait(mark, hidden={})
            append_turn(prior)

            def refreshed(item):
                rail, cards = by_item(item)
                return rail == ['660', '2', '65%'] and cards[0][-1] == '$0.0048'

            updated = wait_event(process, events, 'dockreadouts', refreshed)
            if check_order:
                assert updated['order'] == order, updated
            send_command(process, 'quit')
            assert process.wait(timeout=12) == 0
            return {**placed, 'readouts': readings, 'updatedWhileMainHidden': updated, 'savedSpecificDisplay': selected is not None}
        return collect

    results = []
    for index, (side, selected, primary, auto_hide) in enumerate(cases):
        case = root / f'case-{index + 1}'
        prior, _ = fixture(case)
        profile, env = roots_and_settings(case)
        settings(case, profile, True)
        codex, = (case / 'home/.codex/sessions').rglob('rollout-*.jsonl')
        write_quota(codex, 35, 600)
        prefs = case / 'usage/edge-dock.json'
        saved = {'enabled': True, 'edge': side, 'display': selected, 'autoHide': auto_hide}
        order = ['Today', 'Sessions', 'Quota']
        if check_order and index == len(cases) - 1:
            saved['order'] = ['limits', 'usage', 'sessions']
            order = ['Quota', 'Today', 'Sessions']
        prefs.write_text(json.dumps(saved), encoding='utf-8')
        results.append(run_app(case, env, command, launch(side, selected, primary, auto_hide, prior, order), True))
        assert json.loads(prefs.read_text(encoding='utf-8')) == saved
    return {'testCases': results, 'savedDisplayKeptWhenUnavailable': displays == 1}


def check_javis(root, env, profile, command, url):
    def collect(process, edge):
        def target():
            with suppress(OSError, ValueError):
                for page in read_json(f'{url}/json/list'):
                    parsed = urlsplit(page['url'])
                    if parsed.path.replace('\\', '/').endswith('renderer/edgeDock/index.html') and parse_qs(parsed.query).get('surface') == ['rail']:
                        return page['webSocketDebuggerUrl']
        socket = repeat_until(target, 'Javis Edge Dock rail', process)
        with closing(DevTools(socket)) as renderer:
            def sample():
                try:
                    return renderer.evaluate('''(() => {
                      const root = document.querySelector('#edgeDockRoot');
                      if (!root?.innerText.includes('400')) return null;
                      return {railText:root.innerText.trim(), bounds:[screenX,screenY,outerWidth,outerHeight],
                        display:[screen.availLeft,screen.availTop,screen.availWidth,screen.availHeight]};
                    })()''')
                except RuntimeError as error:
                    if 'Cannot find default execution context' in str(error):
                        return None
                    raise
            result = repeat_until(sample, 'Javis Edge Dock usage readout', process, timeout=45)
        x, y, width, height = result['bounds']
        left, top, work_width, work_height = result['display']
        assert width == 64
        assert x == (left if edge == 'left' else left + work_width - width)
        assert y == top + 8 + ((work_height - height - 16) * 3 + 5) // 10
        with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
            with suppress(OSError, websocket.WebSocketException):
                browser.call('Browser.close')
        process.wait(timeout=12)
        return {'edge': edge, **result}

    results = []
    saved_settings = profile / 'settings.json'
    for edge in ('left', 'right'):
        saved = json.loads(saved_settings.read_text(encoding='utf-8'))
        saved.update(edgeDockEnabled=True, edgeDockMode='always', edgeDockSide=edge, edgeDockOffset=0.3,
                     edgeDockItems=[{'type': 'stat', 'metric': 'today'}])
        saved_settings.write_text(json.dumps(saved), encoding='utf-8')
        results.append(run_app(root, env, command, lambda process: collect(process, edge), False))
    return {'alwaysVisibleRails': results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('rust', 'electron'))
    parser.add_argument('--display-count', type=int, choices=(1, 2), default=2)
    parser.add_argument('--secondary-display', default=r'\\.\DISPLAY2')
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--reference-install', type=Path)
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--check-order', action='store_true')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    install = args.reference_install or Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != args.scanner_sha256:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    rust = args.engine == 'rust'
    with tempfile.TemporaryDirectory(prefix='token-monitor-edge-dock-') as folder:
        root = Path(folder)
        if rust:
            artifact = args.rust_exe.resolve(strict=True)
            command = [str(artifact), '--benchmark', '--scanner', str(scanner)]
            result = check_rust(root, command, args.display_count, args.secondary_display, args.check_order)
        else:
            fixture(root)
            profile, env = roots_and_settings(root)
            settings(root, profile, False)
            artifact = install / 'resources/app.asar'
            port = port_for_run()
            command = [str(install / 'Token Monitor.exe'), f'--user-data-dir={profile}', '--no-first-run',
                       f'--remote-debugging-port={port}', '--remote-debugging-address=127.0.0.1']
            result = check_javis(root, env, profile, command, f'http://127.0.0.1:{port}')
    outcome = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact), **result}
    args.output.write_text(json.dumps(outcome, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(outcome), flush=True)


if __name__ == '__main__':
    main()
