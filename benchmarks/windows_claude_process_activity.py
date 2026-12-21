"""Replay late Claude Code process activity in an isolated Windows session."""

import argparse
from contextlib import closing, suppress
from datetime import datetime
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
from windows_baseline import (DevTools, RenderEvents, iso, json_lines, port_for_run, read_json,
                              repeat_until, roots_and_settings, send_command, wait_total)
from windows_collection import widget_url
from windows_session_details import CLAUDE_ID, CLAUDE_TITLE, fixture
from windows_session_search import SCANNER_SHA, digest


TOKENS = 290
STATES = ('running', 'waiting', 'idle')
POLL_TIMEOUT = 24
RENEWAL_SECONDS = 32
NEW_ID = '990e64b1-34cd-4188-9d9c-c0938e23ef10'
FIRST_TOKENS = 65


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


def process_record(root, child, started, status, session_id=CLAUDE_ID):
    registry = root / 'home/.claude/sessions'
    registry.mkdir(exist_ok=True)
    path = registry / f'{child.pid}.json'
    pending = path.with_suffix('.tmp')
    stamp = formatdate(started).replace(',', '').removesuffix(' -0000')
    pending.write_text(json.dumps({
        'pid': child.pid, 'pidDomain': 'win32', 'sessionId': session_id,
        'entrypoint': 'cli', 'status': status, 'procStart': stamp,
    }), encoding='utf-8')
    pending.replace(path)


def test_process():
    return subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(300)'],
                            creationflags=subprocess.CREATE_NO_WINDOW, stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def hold_capture(root, phases, enabled):
    if enabled:
        print(json.dumps(phases), flush=True)
        deadline = time.monotonic() + 90
        while not (root / 'continue').exists() and time.monotonic() < deadline:
            time.sleep(0.25)


def verify_renewal(observe, expected):
    began = time.monotonic()
    while time.monotonic() - began < RENEWAL_SECONDS:
        time.sleep(1)
        assert observe() == expected, 'The live process lease stopped renewing'


def exercise(app, root, sample, hold=False):
    assert not (root / 'home/.claude/sessions').exists()
    transcript = root / 'home/.claude/projects/fixture-workspace' / f'{CLAUDE_ID}.jsonl'
    original = digest(transcript)
    phases = {'transcript': wait_state(app, sample, 'running', 'transcript without registry')}
    child = test_process()
    try:
        started = psutil.Process(child.pid).create_time()
        process_record(root, child, started, 'waiting')
        phases['lateRegistry'] = wait_state(app, sample, 'waiting', 'late registry')
        verify_renewal(sample, ('waiting', TOKENS))
        phases['renewedAfterSeconds'] = RENEWAL_SECONDS
        hold_capture(root, phases, hold)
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


def exercise_before_usage(app, root, sample, hold, first_reply):
    def wait(phase, rows, tokens, unmeasured, pending_state=None):
        current = None

        def matches():
            nonlocal current
            current = sample()
            if current and (sum(current[state] for state in STATES), current['tokens'], current['unmeasured']) == (
                rows, tokens, unmeasured,
            ) and (pending_state is None or current[f'unmeasured_{pending_state}'] == unmeasured):
                return {field: current[field] for field in (
                    *STATES, 'tokens', 'unmeasured', 'unmeasured_running', 'unmeasured_waiting',
                )}
            time.sleep(0.25)
            return None

        try:
            return repeat_until(matches, phase, app, timeout=POLL_TIMEOUT)
        except TimeoutError as error:
            raise RuntimeError(
                f'{phase}: wanted {rows} rows, {tokens} tokens, {unmeasured} unmeasured, '
                f'pending state {pending_state}; last sample {current}'
            ) from error

    transcript_dir = root / 'home/.claude/projects/fixture-workspace'
    original = digest(transcript_dir / f'{CLAUDE_ID}.jsonl')
    new_transcript = transcript_dir / f'{NEW_ID}.jsonl'
    phases = {'recordedBaseline': wait('recorded baseline', 1, TOKENS, 0)}
    child = test_process()
    try:
        started = psutil.Process(child.pid).create_time()
        process_record(root, child, started, 'waiting', NEW_ID)
        phases['beforeUsage'] = wait('process before usage', 2, TOKENS, 1, 'waiting')
        assert not new_transcript.exists()
        def waiting_state():
            current = sample()
            return (current['unmeasured'], current['unmeasured_waiting'], current['tokens']) if current else None

        verify_renewal(waiting_state, (1, 1, TOKENS))
        phases['renewedAfterSeconds'] = RENEWAL_SECONDS
        hold_capture(root, phases, hold)
        process_record(root, child, started, 'idle', NEW_ID)
        phases['idleRemoved'] = wait('idle removes the unmeasured row', 1, TOKENS, 0)
        process_record(root, child, started, 'busy', NEW_ID)
        phases['runningBeforeUsage'] = wait('running before usage', 2, TOKENS, 1, 'running')
        child.terminate()
        child.wait(timeout=10)
        phases['unmeasuredAfterExit'] = wait('exit removes the unmeasured row', 1, TOKENS, 0)
        child = test_process()
        started = psutil.Process(child.pid).create_time()
        process_record(root, child, started, 'busy', NEW_ID)
        wait('same identity starts again', 2, TOKENS, 1, 'running')
        first_reply.update(sessionId=NEW_ID, timestamp=iso(datetime.now().astimezone()))
        first_reply['message']['stop_reason'] = 'tool_use'
        json_lines(new_transcript, [
            {'type': 'custom-title', 'customTitle': 'First generated reply', 'sessionId': NEW_ID},
            first_reply,
        ])
        phases['firstUsage'] = wait('recorded row replaces unmeasured row', 2, TOKENS + FIRST_TOKENS, 0)
        child.terminate()
        child.wait(timeout=10)
        phases['recordedAfterExit'] = wait('recorded usage remains after process exit', 2, TOKENS + FIRST_TOKENS, 0)
        assert digest(transcript_dir / f'{CLAUDE_ID}.jsonl') == original
        return phases
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=10)


def single_row(sample):
    snapshot = sample()
    if snapshot is None:
        return None
    states = [state for state in STATES if snapshot[state] == 1]
    assert len(states) == 1 and sum(snapshot[state] for state in STATES) == 1
    return states[0], snapshot['tokens']


def rust(app, root, hold, first_reply):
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
            return fields
        return None

    result = (exercise(app, root, lambda: single_row(sample()), hold) if first_reply is None
              else exercise_before_usage(app, root, sample, hold, first_reply))
    send_command(app, 'quit')
    assert app.wait(timeout=10) == 0
    return result


def javis(app, root, port, hold, first_reply):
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
            if first_reply is not None:
                return window.evaluate("""(() => {
                    const totals = {idle: 0, running: 0, waiting: 0, tokens: 0,
                                    unmeasured: 0, unmeasured_running: 0, unmeasured_waiting: 0};
                    for (const row of document.querySelectorAll('#breakdown > .row')) {
                        if (!row.querySelector('.row-title')) continue;
                        const mark = row.querySelector('.row-live');
                        const state = mark?.classList.contains('is-waiting') ? 'waiting'
                            : mark?.classList.contains('is-active') ? 'running' : 'idle';
                        totals[state] += 1;
                        if (row.dataset.tokenDataUnavailable === 'true') {
                            totals.unmeasured += 1;
                            if (state !== 'idle') totals[`unmeasured_${state}`] += 1;
                        } else {
                            totals.tokens += Number(row.querySelector('.row-value').textContent.replaceAll(',', ''));
                        }
                    }
                    return totals;
                })()""")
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

        result = (exercise(app, root, sample, hold) if first_reply is None
                  else exercise_before_usage(app, root, sample, hold, first_reply))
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
    parser.add_argument('--before-usage', action='store_true')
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
        _, transcript, _, first_reply = fixture(root)
        first_reply = first_reply if args.before_usage else None
        rows = [json.loads(line) for line in transcript.read_text(encoding='utf-8').splitlines()]
        rows[-1]['message']['stop_reason'] = 'tool_use'
        json_lines(transcript, rows)
        if is_rust:
            usage = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage')
            usage.mkdir()
            cadence = 'live' if args.before_usage else 'smart'
            (usage / 'collection.json').write_text(json.dumps({'cadence': cadence}), encoding='utf-8')
            (usage / 'appearance.json').write_text('{"theme":"light"}', encoding='utf-8')
            env['TOKEN_MONITOR_BENCHMARK_VIEWPORT'] = '[95,110,900,700]'
            cmd = [str(exe), '--benchmark', '--scanner', str(scanner)]
            return run_app(root, env, cmd, lambda app: rust(app, root, hold, first_reply), True)
        port = port_for_run()
        settings = profile / 'settings.json'
        data = json.loads(settings.read_text(encoding='utf-8'))
        data.update(theme='light', themeBase='light', macGlassFollowSystem=False,
                    themeColors=dict(accent='#252423', chart='#167e96', bg='#f7f6f4',
                                     text='#252423', muted='#525158'),
                    lastViewState={'period': 'today', 'breakdown': 'session'},
                    windowBounds={'x': 95, 'y': 110, 'width': 900, 'height': 700})
        settings.write_text(json.dumps(data), encoding='utf-8')
        cmd = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
               '--remote-debugging-address=127.0.0.1', '--no-first-run',
               '--disable-backgrounding-occluded-windows']
        return run_app(root, env, cmd, lambda app: javis(app, root, port, hold, first_reply), False)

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
