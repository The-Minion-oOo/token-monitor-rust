"""Compare Windows subscription prices and renewal dates with the pinned Javis helpers."""

import argparse
from decimal import Decimal
import hashlib
import json
import math
from pathlib import Path
from queue import Empty
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, roots_and_settings, send_command


def record(id, provider, amount, start, **changes):
    """One plan in the format the desktop apps share, with amounts in hundredths."""
    terms = dict(planName='', amountMinor=amount, currency='USD', interval='month',
                 intervalCount=1, startDate=start, endDate=None, autoRenew=True,
                 nextRenewalOverride=None) | changes
    return dict(id=id, provider=provider, kind='subscription', bindingMode='none',
                periods=[dict(terms, id='per_1')], **terms)


def changed(record, **changes):
    return dict(record, **changes, periods=[dict(record['periods'][0], **changes)])


def reference(javis, plans, day):
    node = """
const fs = require('node:fs');
const path = require('node:path');
const dir = path.join(process.argv[1], 'src/shared');
const api = require(path.join(dir, 'subscriptionDisplay.js'));
const currency = require(path.join(dir, 'currency.js'));
const { plans, day } = JSON.parse(fs.readFileSync(0, 'utf8'));
const parsed = plans.map(plan => api.normalizeSubscription(plan, { currencyApi: currency }));
const dates = parsed.map(plan => ({
  next_renewal: api.nextRenewalDate(plan, day) || null,
  ends: api.coverageStopDate(plan) || null
}));
console.log(JSON.stringify({ dates, monthly_usd: api.monthlyTotalUsd(parsed, currency, day) }));
"""
    result = subprocess.run(['node', '-e', node, str(javis)], encoding='utf-8',
                            input=json.dumps({'plans': plans, 'day': day}),
                            capture_output=True, check=True, timeout=10)
    return json.loads(result.stdout)


def check(exe, scanner, javis, root):
    _, env = roots_and_settings(root)
    saved = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage')
    profile = saved / 'billing.json'
    saved.mkdir(parents=True, exist_ok=True)
    # Written by a version that kept plans and top-ups in two files.
    older = {
        'subscriptions.json': [dict(
            tool='codex', account='Personal', name='', currency='USD', hundredths=2000,
            interval='month', count=1, first_charge='2025-01-31', auto_renew=True,
            custom_date=None)],
        'top-ups.json': [],
    }
    older = {name: json.dumps(rows).encode('utf-8') for name, rows in older.items()}
    for name, data in older.items():
        (saved / name).write_bytes(data)
    plans = [
        record('imported', 'codex', 2000, '2025-01-31'),
        record('annual', 'claude', 24000, '2024-02-29', interval='year'),
        record('quarterly', 'claude', 90000, '2025-01-15', currency='HKD', intervalCount=3),
        record('ended', 'codex', 3000, '2026-01-31', autoRenew=False, endDate='2026-04-30'),
    ]
    expected_prices = ['$20.00 USD', '$240.00 USD', 'HK$900.00 HKD', '$30.00 USD']
    observations = []

    def run(process, restart):
        events = RenderEvents(process)

        def get(command):
            started = time.perf_counter()
            send_command(process, command)
            stop = started + 15
            while time.perf_counter() < stop:
                try:
                    item = events.events.get(timeout=max(0.01, stop-time.perf_counter()))
                except Empty:
                    break
                if isinstance(item, Exception):
                    raise item
                at, payload = item
                if at >= started and payload['event'] == 'billing':
                    return {**payload['report'], 'elapsed_ms': round((at-started)*1000, 1)}
            raise AssertionError(f'No billing event for {command.split()[0]}')

        def date_case(case, day):
            observed = get('subscriptions ' + day)
            mapped = reference(javis, plans, day)
            assert observed['error'] is None, observed
            rows = observed['records']
            assert [row['price'] for row in rows] == expected_prices, rows
            assert [row['id'] for row in rows] == [plan['id'] for plan in plans]
            dates = [{key: row[key] for key in ('next_renewal', 'ends')} for row in rows]
            assert dates == mapped['dates'], (case, dates, mapped['dates'])
            assert math.isclose(observed['monthly_usd'], mapped['monthly_usd'], abs_tol=1e-10)
            observations.append({'scenario': case, 'date': day, 'windows': observed,
                                 'reference': mapped})

        def save(plan):
            return get('save-billing ' + json.dumps(plan))

        if restart:
            plans[0]['id'] = json.loads(profile.read_bytes())['subscriptions'][0]['id']
            date_case('saved plan price, renewal and end date after restart', '2026-04-30')
        else:
            imported = get('subscriptions 2026-02-28')
            assert [row['price'] for row in imported['records']] == expected_prices[:1], imported
            assert not profile.exists(), 'Reading the older files must not write a new one'
            plans[0]['id'] = imported['records'][0]['id']
            observations.append({'scenario': 'older files are read', 'windows': imported})
            for plan in plans[1:]:
                response = save(plan)
                assert response['error'] is None, response
            date_case('February month end and leap-year annual anchor', '2026-02-28')
            date_case('original day after the short month', '2026-03-01')
            plans[0] = changed(plans[0], nextRenewalOverride='2026-03-03')
            plans[1] = changed(plans[1], amountMinor=23999)
            expected_prices[1] = '$239.99 USD'
            for plan in plans[:2]:
                response = save(plan)
                assert response['error'] is None, response
            date_case('moved renewal', '2026-03-01')
            date_case('later renewals follow the moved date', '2026-03-04')
            date_case('quarterly charge due today', '2026-04-15')
            date_case('end boundary excludes cancelled plan from monthly total', '2026-04-30')
            date_case('leap day restored when available', '2028-02-01')
            original = profile.read_bytes()
            for name, invalid in (
                ('invalid date', changed(plans[0], id='bad', startDate='2026-02-30')),
                ('negative price', changed(plans[0], id='bad', amountMinor=-1)),
            ):
                response = save(invalid)
                assert response['error'] is not None, response
                assert [row['price'] for row in response['records']] == expected_prices
                assert profile.read_bytes() == original
                observations.append({'scenario': name, 'windows': response})
            replaced = json.loads(original)
            replaced['subscriptions'][3]['note'] = 'Changed by another app'
            newer = dict(json.loads(original), version=99)
            for name, on_disk in (
                ('externally changed file stays intact', json.dumps(replaced).encode('utf-8')),
                ('file from a newer version stays intact', json.dumps(newer).encode('utf-8')),
                ('unreadable file stays intact', b'invalid subscription data'),
            ):
                profile.write_bytes(on_disk)
                response = save(changed(plans[0], amountMinor=6100))
                assert response['error'] is not None, response
                assert [row['price'] for row in response['records']] == expected_prices
                assert profile.read_bytes() == on_disk
                observations.append({'scenario': name, 'windows': response})
            profile.write_bytes(original)
        for name, data in older.items():
            assert (saved / name).read_bytes() == data, f'{name} changed'
        send_command(process, 'quit')
        assert process.wait(timeout=10) == 0

    command = [exe, '--benchmark', '--scanner', scanner]
    run_app(root, env, command, lambda process: run(process, False), rust=True)
    run_app(root, env, command, lambda process: run(process, True), rust=True)
    return observations


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--javis', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True)
    javis = args.javis.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-subscriptions-') as temp:
        observations = check(exe, scanner, javis, Path(temp))
    with exe.open('rb') as artifact:
        result = {'exe_sha256': hashlib.file_digest(artifact, 'sha256').hexdigest(),
                  'observations': observations}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f'Verified {len(observations)} Windows subscription scenarios.')


if __name__ == '__main__':
    main()
