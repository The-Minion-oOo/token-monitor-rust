"""Compare the Windows currency label while the Hub continues to report USD."""

import argparse
from contextlib import closing, suppress
from datetime import UTC, datetime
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
from windows_model_pricing import RATE_KEYS, RATES, fixture, periods
from windows_session_search import SCANNER_SHA, digest

# These values exercise display arithmetic and do not represent market quotes.
CACHE = {'USD': 1, 'AUD': 1.5, 'BRL': 5.5, 'CAD': 1.4, 'CHF': 0.8, 'CNY': 7,
         'EUR': 0.75, 'GBP': 0.8, 'HKD': 7.8, 'INR': 90, 'JPY': 155.5,
         'KRW': 1400, 'SGD': 1.3, 'TWD': 31.5}


def prepare(root, profile, rust, code, overrides, *, cached=True):
    rates = [{key: value if key == 'modelId' else value * 1000 for key, value in row.items()}
             for row in RATES]
    stamp = datetime.now(UTC)
    cache = {'date': stamp.date().isoformat(), 'rates': CACHE}
    if rust:
        models = {row['modelId']: {key: row[field] for field, key in RATE_KEYS.items() if field in row}
                  for row in rates}
        (root / 'tokscale/custom-pricing.json').write_text(json.dumps({'models': models}), encoding='utf-8')
        state = root / 'usage'
        state.mkdir(exist_ok=True)
        display = {'currency': code, 'overrides': overrides}
        if cached:
            display['cache'] = {**cache, 'fetched_at': stamp.isoformat()}
        (state / 'display-currency.json').write_text(json.dumps(display), encoding='utf-8')
    else:
        path = profile / 'settings.json'
        saved = json.loads(path.read_text(encoding='utf-8'))
        saved.update(currency=code, currencyRates=overrides, customModelPricing=rates)
        path.write_text(json.dumps(saved), encoding='utf-8')
        if cached:
            (profile / 'exchange-rates.json').write_text(
                json.dumps({**cache, 'fetchedAt': int(stamp.timestamp() * 1000)}), encoding='utf-8',
            )


def check_usd(process, port, secret):
    def ready():
        today = periods(port, secret).get('today', {})
        if today.get('totalTokens') == 400 and math.isclose(today.get('costUsd', -1), 3, abs_tol=1e-10):
            return {'totalTokens': today['totalTokens'], 'costUsd': today['costUsd']}
        return None

    return repeat_until(ready, '400 Hub tokens and $3 USD', process, timeout=45)


def rust_label(process, expected):
    events = RenderEvents(process)
    deadline = time.perf_counter() + 35
    seen = None
    try:
        while time.perf_counter() < deadline:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
            if isinstance(item, Exception):
                raise item
            _, event = item
            if event['event'] != 'currency':
                continue
            seen = event['amount']
            if seen == expected:
                return seen
    except Empty:
        pass
    raise ValueError(f'Rust expected {expected!r}, displayed {seen!r}')


def javis_label(process, debug, expected):
    url = f'http://127.0.0.1:{debug}'

    def target():
        try:
            pages = read_json(f'{url}/json/list')
        except (OSError, ValueError):
            return None
        return next((page['webSocketDebuggerUrl'] for page in pages
                     if urlsplit(page['url']).path.replace('\\', '/').endswith(APP_PAGE)), None)

    with closing(DevTools(repeat_until(target, 'Javis widget', process))) as widget:
        def ready():
            label = widget.evaluate('''(() => {
                const cost = document.getElementById('cost');
                return cost?.getClientRects().length && !document.hidden ? cost.innerText.trim() : null;
            })()''')
            return label if label == expected else None

        try:
            return repeat_until(ready, f'Javis displayed {expected}', process, timeout=30)
        except TimeoutError as error:
            seen = widget.evaluate("document.getElementById('cost')?.innerText")
            raise ValueError(f'Javis expected {expected!r}, displayed {seen!r}') from error


def replay(root, exe, scanner, rust, code, overrides, expected):
    fixture(root)
    profile, env = roots_and_settings(root)
    prepare(root, profile, rust, code, overrides)
    port = port_for_run()
    secret = secrets.token_urlsafe(32)
    if rust:
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
                   '--hub-bind', f'127.0.0.1:{port}']
    else:
        path = profile / 'settings.json'
        saved = json.loads(path.read_text(encoding='utf-8'))
        saved.update(hubMode='host', hubHostPort=port, hubHostSecret=secret)
        path.write_text(json.dumps(saved), encoding='utf-8')
        debug = port_for_run()
        command = [str(exe), f'--user-data-dir={profile}', '--no-first-run',
                   f'--remote-debugging-port={debug}', '--remote-debugging-address=127.0.0.1']

    def collect(process):
        label = rust_label(process, f'{expected} {code}') if rust else javis_label(process, debug, expected)
        usd = check_usd(process, port, secret)
        if rust:
            send_command(process, 'quit')
        else:
            target = read_json(f'http://127.0.0.1:{debug}/json/version')['webSocketDebuggerUrl']
            with closing(DevTools(target)) as browser, suppress(OSError, websocket.WebSocketException):
                browser.call('Browser.close')
        process.wait(timeout=12)
        return {'label': label, **usd}

    first = run_app(root, env, command, collect, rust)
    again = run_app(root, env, command, collect, rust)
    if first != again:
        raise ValueError('The display or USD total changed after restart')
    return {**again, 'sameAfterRestart': True}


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
    with tempfile.TemporaryDirectory(prefix='token-monitor-currency-') as folder:
        root = Path(folder)
        manual = replay(root / 'manual', exe, scanner, rust, 'EUR', {'EUR': 0.9}, '€2.70')
        cached = replay(root / 'cached', exe, scanner, rust, 'JPY', {}, 'JP¥467')
    artifact = exe if rust else install / 'resources/app.asar'
    output = {'engine': args.engine, 'scannerSha256': scanner_sha, 'appSha256': digest(artifact),
              'manualEur': manual, 'cachedJpy': cached}
    args.output.write_text(json.dumps(output, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(output), flush=True)


if __name__ == '__main__':
    main()
