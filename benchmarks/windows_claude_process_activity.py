"""Replay late Claude Code process activity in an isolated Windows session."""

import argparse
from contextlib import closing, suppress
from email.utils import formatdate
import json
import os
from pathlib import Path
from queue import Empty
import subprocess
import sys
import tempfile
import time

import psutil
import websocket

from windows_activity import run_app
from windows_baseline import (DevTools, RenderEvents, json_lines, port_for_run, read_json,
                              repeat_until, roots_and_settings, send_command, wait_total)
from windows_collection import widget_url
from windows_session_details import CLAUDE_ID, CLAUDE_TITLE, fixture
from windows_session_search import SCANNER_SHA, digest


TOKENS = 290
STATES = ('running', 'waiting', 'idle')
POLL_TIMEOUT = 24
RENEWAL_SECONDS = 32


def wait_state(app, sample, state, phase):
    last = None

    def matches():
        nonlocal last
        last = sample()
        if last == (state, TOKENS):
            return True
        time.sleep(0.25)
        return None

    try:
        repeat_until(matches, phase, app, timeout=POLL_TIMEOUT)
    except TimeoutError as error:
        raise RuntimeError(f'{phase}: expected {(state, TOKENS)}, saw {last}') from error
    return {'state': state, 'tokens': TOKENS}


def process_record(root, child, started, status):
    registry = root / 'home/.claude/sessions'
    registry.mkdir(exist_ok=True)
    path = registry / f'{child.pid}.json'
    pending = path.with_suffix('.tmp')
    stamp = formatdate(started).replace(',', '').removesuffix(' -0000')
    pending.write_text(json.dumps({
        'pid': child.pid, 'pidDomain': 'win32', 'sessionId': CLAUDE_ID,
        'entrypoint': 'cli', 'status': status, 'procStart': stamp,
    }), encoding='utf-8')
    pending.replace(path)


def exercise(app, root, sample, hold=False):
    assert not (root / 'home/.claude/sessions').exists()
    transcript = root / 'home/.claude/projects/fixture-workspace' / f'{CLAUDE_ID}.jsonl'
    original = digest(transcript)
    phases = {'transcript': wait_state(app, sample, 'running', 'transcript without registry')}
    child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(180)'],
                             creationflags=subprocess.CREATE_NO_WINDOW,
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL)
    try:
        started = psutil.Process(child.pid).create_time()
        process_record(root, child, started, 'waiting')
        phases['lateRegistry'] = wait_state(app, sample, 'waiting', 'late registry')
        began = time.monotonic()
        while time.monotonic() - began < RENEWAL_SECONDS:
            time.sleep(1)
            assert sample() == ('waiting', TOKENS), 'The live process lease stopped renewing'
        phases['renewedAfterSeconds'] = RENEWAL_SECONDS
        if hold:
            print(json.dumps(phases), flush=True)
            deadline = time.monotonic() + 90
            while not (root / 'continue').exists() and time.monotonic() < deadline:
                time.sleep(0.25)
        process_record(root, child, started, 'idle')
        phases['idleLease'] = wait_state(app, sample, 'idle', 'idle process overrides transcript')
        process_record(root, child, started + 2, 'waiting')
        phases['wrongStart'] = wait_state(app, sample, 'running', 'wrong process start')
        process_record(root, child, started, 'waiting')
        phases['restored'] = wait_state(app, sample, 'waiting', 'restored process identity')
        child.terminate()
        child.wait(timeout=10)
        phases['processExited'] = wait_state(app, sample, 'running', 'process exited with its record present')
        assert digest(transcript) == original, 'The generated transcript changed during the registry replay'
        return phases
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=10)


def rust(app, root, hold):
    events = RenderEvents(app)
    events.wait(0, render={'tokens': TOKENS})
    start = time.perf_counter()
    send_command(app, 'sessions')
    events.wait(start, sessions={'matches': 1})

    def sample():
        requested = time.perf_counter()
        send_command(app, 'inspect-session-activity')
        deadline = requested + 2
        while time.perf_counter() < deadline:
            try:
                event = events.events.get(timeout=max(0, deadline - time.perf_counter()))
            except Empty:
                return None
            if isinstance(event, Exception):
                raise event
            received, fields = event
            if received < requested or fields.get('event') != 'sessionactivity':
                continue
            states = [state for state in STATES if fields[state] == 1]
            assert len(states) == 1 and sum(fields[state] for state in STATES) == 1
            return states[0], fields['tokens']
        return None

    result = exercise(app, root, sample, hold)
    send_command(app, 'quit')
    assert app.wait(timeout=10) == 0
    return result


def javis(app, root, port, hold):
    base = f'http://127.0.0.1:{port}'
    with closing(DevTools(widget_url(base, app))) as window:
        repeat_until(lambda: window.evaluate('Boolean(window.tokenMonitor?.getSettings)') or None,
                     'renderer preload', app)
        assert window.evaluate('window.tokenMonitor.getSettings().then(settings => settings.deviceId)') == 'benchmark-windows'
        wait_total(window, 'totalTokens', TOKENS, app)
        window.evaluate("""(() => {
            if (!document.getElementById('sessionSearchToggle').classList.contains('hidden')) return;
            document.querySelector('#viewSwitcher .view-switcher-disclosure').click();
            document.querySelector('#viewSwitcherMenu [data-view="session"]').click();
        })()""")
        selector = json.dumps(CLAUDE_TITLE)

        def sample():
            row = window.evaluate(f"""(() => {{
                const title = [...document.querySelectorAll('#breakdown .row-title')]
                    .find(node => node.textContent.trim() === {selector});
                if (!title) return null;
                const row = title.closest('.row');
                const mark = row.querySelector('.row-live');
                const state = mark?.classList.contains('is-waiting') ? 'waiting'
                    : mark?.classList.contains('is-active') ? 'running' : 'idle';
                return [state, Number(row.querySelector('.row-value').textContent.replaceAll(',', ''))];
            }})()""")
            return tuple(row) if row else None

        result = exercise(app, root, sample, hold)
    with closing(DevTools(read_json(f'{base}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    assert app.wait(timeout=12) == 0
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('rust', 'javis'))
    parser.add_argument('--reference-install', type=Path, required=True)
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--capture-root', type=Path, help='Keep the isolated Waiting view open briefly in this new folder')
    args = parser.parse_args()
    install = args.reference_install.resolve(strict=True)
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    if digest(scanner) != args.scanner_sha256:
        parser.error('The reference scanner hash differs from the requested scanner')
    is_rust = args.engine == 'rust'
    exe = args.rust_exe.resolve(strict=True) if is_rust else install / 'Token Monitor.exe'
    output = {
        'engine': args.engine, 'scannerSha256': digest(scanner), 'exeSha256': digest(exe),
        'javisAsarSha256': digest(install / 'resources/app.asar'),
    }

    def replay(root, hold):
        profile, env = roots_and_settings(root)
        _, transcript, _, _ = fixture(root)
        rows = [json.loads(line) for line in transcript.read_text(encoding='utf-8').splitlines()]
        rows[-1]['message']['stop_reason'] = 'tool_use'
        json_lines(transcript, rows)
        if is_rust:
            usage = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage')
            usage.mkdir()
            (usage / 'collection.json').write_text('{"cadence":"smart"}', encoding='utf-8')
            (usage / 'appearance.json').write_text('{"theme":"light"}', encoding='utf-8')
            env['TOKEN_MONITOR_BENCHMARK_VIEWPORT'] = '[95,110,900,700]'
            cmd = [str(exe), '--benchmark', '--scanner', str(scanner)]
            return run_app(root, env, cmd, lambda app: rust(app, root, hold), True)
        port = port_for_run()
        settings = profile / 'settings.json'
        data = json.loads(settings.read_text(encoding='utf-8'))
        data.update(theme='light', themeBase='light', macGlassFollowSystem=False,
                    lastViewState={'period': 'today', 'breakdown': 'session'},
                    windowBounds={'x': 95, 'y': 110, 'width': 900, 'height': 700})
        settings.write_text(json.dumps(data), encoding='utf-8')
        cmd = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
               '--remote-debugging-address=127.0.0.1', '--no-first-run',
               '--disable-backgrounding-occluded-windows']
        return run_app(root, env, cmd, lambda app: javis(app, root, port, hold), False)

    if args.capture_root:
        root = args.capture_root.resolve()
        root.mkdir()
        output.update(replay(root, True))
    else:
        with tempfile.TemporaryDirectory(prefix='token-monitor-claude-registry-') as folder:
            output.update(replay(Path(folder), False))
    args.output.write_text(json.dumps(output, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(output), flush=True)


if __name__ == '__main__':
    main()
