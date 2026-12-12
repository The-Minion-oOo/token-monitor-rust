"""Check titles, archived sessions, and turn usage on generated Windows logs."""

import argparse
from contextlib import closing, suppress
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
from queue import Empty
import re
import sqlite3
import tempfile
import time
from urllib.parse import urlsplit

import websocket

from windows_activity import run_app
from windows_baseline import (
    APP_PAGE, DevTools, RenderEvents, iso, json_lines, port_for_run, read_json, repeat_until,
    roots_and_settings, send_command, wait_total,
)
from windows_session_search import SCANNER_SHA, digest


CODEX_ID = 'eb9b2783-2669-4b26-9622-198b2823a0a0'
CLAUDE_ID = 'fcc241d1-d54a-4f98-b4cf-d47fb7af313b'
CODEX_TITLE = 'Warehouse count audit'
CLAUDE_TITLE = 'Inventory slot review'
CODEX = [[100, 40, 20, 0, 8], [50, 20, 10, 0, 5]]
CLAUDE = [[75, 35, 12, 8, 0], [55, 25, 80, 0, 0]]
LIVE = [25, 20, 15, 5, 0]


def fixture(root):
    now = datetime.now().astimezone()
    old = now.replace(hour=12, minute=0, second=0, microsecond=0) - timedelta(days=12)
    today = max(now.replace(hour=0, minute=0, second=0, microsecond=0), now - timedelta(minutes=3))
    workspace = root / 'fixture-workspace'
    workspace.mkdir(exist_ok=True)
    codex_home = root / 'home/.codex'
    codex = codex_home / 'archived_sessions' / f'rollout-{old:%Y-%m-%dT%H-%M-%S}-{CODEX_ID}.jsonl'
    claude = root / 'home/.claude/projects/fixture-workspace' / f'{CLAUDE_ID}.jsonl'
    header = {'id': CODEX_ID, 'timestamp': iso(old), 'cwd': str(workspace), 'originator': 'codex_cli_rs'}

    def counts(input_, output, cache_read, _cache_write, reasoning):
        return {'input_tokens': input_ + cache_read, 'cached_input_tokens': cache_read,
                'output_tokens': output, 'reasoning_output_tokens': reasoning,
                'total_tokens': input_ + output + cache_read}

    running = [0] * 5
    codex_rows = []
    for index, turn in enumerate(CODEX):
        running = [a + b for a, b in zip(running, turn)]
        codex_rows.append({'timestamp': iso(old + timedelta(seconds=index)), 'type': 'event_msg',
                           'payload': {'type': 'token_count', 'info': {
                               'last_token_usage': counts(*turn), 'total_token_usage': counts(*running),
                           }}})
    json_lines(codex, [
        {'timestamp': iso(old), 'type': 'session_meta', 'payload': header},
        {'timestamp': iso(old), 'type': 'turn_context', 'payload': {'model': 'gpt-5.4', 'cwd': str(workspace)}},
        *codex_rows,
    ])
    # Both builds should find a title that exists only in Codex's state database.
    (codex_home / 'sqlite').mkdir()
    with closing(sqlite3.connect(codex_home / 'sqlite/state_5.sqlite')) as db:
        db.execute('CREATE TABLE threads (id TEXT PRIMARY KEY, name TEXT, title TEXT)')
        db.execute('INSERT INTO threads VALUES (?, ?, ?)', (CODEX_ID, CODEX_TITLE, CODEX_TITLE))
        db.commit()

    def claude_reply(index, turn):
        input_, output, read, write, _ = turn
        return {'type': 'assistant', 'uuid': f'fixture-line-{index}', 'sessionId': CLAUDE_ID,
                'timestamp': iso(today), 'cwd': str(workspace),
                'message': {'id': f'fixture-reply-{index}', 'role': 'assistant',
                            'model': 'claude-sonnet-4-6', 'content': [{'type': 'text', 'text': 'Fixture reply.'}],
                            'usage': {'input_tokens': input_, 'output_tokens': output,
                                      'cache_read_input_tokens': read, 'cache_creation_input_tokens': write}}}

    first, second = (claude_reply(i, row) for i, row in enumerate(CLAUDE))
    json_lines(claude, [
        {'type': 'ai-title', 'aiTitle': 'Generated fixture title', 'sessionId': CLAUDE_ID},
        {'type': 'custom-title', 'customTitle': CLAUDE_TITLE, 'sessionId': CLAUDE_ID},
        first, {**first, 'uuid': 'split-reply-fixture'}, second,
    ])
    return codex, claude, codex_rows[-1], claude_reply(2, LIVE)


def usage_rows(turns):
    return [[row.get(key, 0) for key in ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')]
            for row in turns]


def heartbeat(turn):
    return {'timestamp': turn['timestamp'], 'type': 'event_msg',
            'payload': {'type': 'token_count', 'info': None}}


def rust_details(process, codex, claude, repeated, live):
    events = RenderEvents(process)
    events.wait(0, render={'tokens': sum(sum(row[:4]) for row in CLAUDE)})

    def details(title, expected, command=True):
        mark = time.perf_counter()
        if command:
            send_command(process, f'open-session {title}')
        deadline = mark + 45
        last = None
        while time.perf_counter() < deadline:
            try:
                item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
            except Empty:
                break
            if isinstance(item, Exception):
                raise item
            stamp, event = item
            if stamp < mark or event['event'] != 'turns':
                continue
            last = usage_rows(event['rows'])
            if event['complete'] and last == expected:
                return last
        raise TimeoutError(f'Rust could not show {title} turn rows. Last rows: {last}')

    archived = details(CODEX_TITLE, CODEX)
    current = details(CLAUDE_TITLE, CLAUDE)
    json_lines(claude, [live], mode='a')
    updated = details(CLAUDE_TITLE, CLAUDE + [LIVE], command=False)
    json_lines(codex, [heartbeat(repeated), repeated], mode='a')
    repeated_rows = details(CODEX_TITLE, CODEX)
    db_title = 'Warehouse recount scheduled'
    with closing(sqlite3.connect(codex.parents[1] / 'sqlite/state_5.sqlite')) as db:
        db.execute('UPDATE threads SET name = ? WHERE id = ?', (db_title, CODEX_ID))
        db.commit()
    mark = time.perf_counter()
    send_command(process, f'search {db_title}')
    events.wait(mark, sessions={'matches': 1})
    renamed = 'Warehouse recount approved'
    json_lines(codex.parents[1] / 'session_index.jsonl', [
        {'id': CODEX_ID, 'thread_name': renamed, 'updated_at': iso(datetime.now().astimezone())},
    ])
    mark = time.perf_counter()
    send_command(process, f'search {renamed}')
    events.wait(mark, sessions={'matches': 1})
    send_command(process, 'quit')
    process.wait(timeout=10)
    return {'codex': archived, 'claude': current, 'claudeLive': updated,
            'codexRepeated': repeated_rows, 'codexTitleUpdated': True}


def javis_details(process, port, codex, claude, repeated, live):
    url = f'http://127.0.0.1:{port}'

    def target():
        try:
            pages = read_json(f'{url}/json/list')
        except (OSError, ValueError):
            return None
        return next((p['webSocketDebuggerUrl'] for p in pages
                     if urlsplit(p['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)

    with closing(DevTools(repeat_until(target, 'Javis widget', process))) as widget:
        repeat_until(lambda: widget.evaluate('Boolean(window.tokenMonitor?.getSessionDetail)') or None,
                     'session detail API', process)
        identity = widget.evaluate('window.tokenMonitor.getSettings().then(s => s.deviceId)')
        if identity != 'benchmark-windows':
            raise RuntimeError('Javis did not open the isolated benchmark profile')
        wait_total(widget, 'totalTokens', sum(sum(row[:4]) for row in CLAUDE), process)
        widget.evaluate('''(() => {
            document.querySelector('button[data-period="allTime"]').click();
            document.querySelector('#viewSwitcher .view-switcher-disclosure').click();
            document.querySelector('#viewSwitcherMenu [data-view="session"]').click();
            document.getElementById('sessionSearchToggle').click();
        })()''')

        def search(title, expected):
            widget.evaluate(f'''(() => {{
                const field = document.getElementById('sessionSearchInput');
                field.value = {json.dumps(title)};
                field.dispatchEvent(new Event('input', {{bubbles:true}}));
            }})()''')

            def count():
                status = widget.evaluate("document.getElementById('sessionSearchStatus').textContent")
                match = re.search(r'\d[\d,]*', status or '')
                return status if match and int(match[0].replace(',', '')) == expected else None

            return repeat_until(count, f'{expected} Javis results for {title}', process, timeout=20)

        def details(tool, id):
            payload = {'client': tool, 'sessionId': id, 'period': 'total'}
            result = widget.evaluate(f'window.tokenMonitor.getSessionDetail({json.dumps(payload)})')
            return usage_rows([turn['tokens'] for exchange in result.get('exchanges', [])
                               for turn in exchange['turns']]) if result else []

        search(CODEX_TITLE, 1)
        archived = details('codex', codex.stem)
        search('unmatched-session-title-42c1', 0)
        search(CLAUDE_TITLE, 1)
        current = details('claude', CLAUDE_ID)
        if (archived, current) != (CODEX, CLAUDE):
            raise ValueError(f'Javis baseline turn rows differ: {archived}, {current}')
        json_lines(claude, [live], mode='a')

        def latest():
            result = details('claude', CLAUDE_ID)
            return result if result == CLAUDE + [LIVE] else None

        updated = repeat_until(latest, 'Javis live Claude turn', process, timeout=25)
        json_lines(codex, [heartbeat(repeated), repeated], mode='a')
        repeated_rows = details('codex', codex.stem)

    with closing(DevTools(read_json(f'{url}/json/version')['webSocketDebuggerUrl'])) as browser:
        with suppress(OSError, websocket.WebSocketException):
            browser.call('Browser.close')
    process.wait(timeout=12)
    return {'codex': archived, 'claude': current, 'claudeLive': updated, 'codexRepeated': repeated_rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('engine', choices=('electron', 'rust'))
    parser.add_argument('--rust-exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    install = Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != SCANNER_SHA:
        raise RuntimeError('Installed Tokscale differs from the pinned Windows baseline')
    rust = args.engine == 'rust'
    exe = args.rust_exe.resolve(strict=True) if rust else install / 'Token Monitor.exe'
    with tempfile.TemporaryDirectory(prefix='token-monitor-session-details-') as folder:
        root = Path(folder)
        inputs = fixture(root)
        profile, env = roots_and_settings(root)
        if rust:
            command = [str(exe), '--benchmark', '--scanner', str(scanner)]
            result = run_app(root, env, command, lambda process: rust_details(process, *inputs), True)
        else:
            port = port_for_run()
            command = [str(exe), f'--user-data-dir={profile}', f'--remote-debugging-port={port}',
                       '--remote-debugging-address=127.0.0.1', '--no-first-run',
                       '--disable-backgrounding-occluded-windows']
            result = run_app(root, env, command, lambda process: javis_details(process, port, *inputs), False)
    artifact = exe if rust else install / 'resources/app.asar'
    output = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact), **result}
    args.output.write_text(json.dumps(output, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result))


if __name__ == '__main__':
    main()
