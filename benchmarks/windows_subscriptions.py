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


def draft(tool, account, price, start, **changes):
    return dict(tool=tool, account=account, price=price, first_charge=start,
                **(dict(name='', currency='USD', interval='month', count=1,
                        auto_renew=True, custom_date='') | changes))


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
    records = [{
        'id': plan['account'],
        'provider': plan['tool'],
        'amountMinor': int(Decimal(plan['price']) * 100),
        'currency': plan['currency'],
        'interval': plan['interval'],
        'intervalCount': plan['count'],
        'startDate': plan['first_charge'],
        'autoRenew': plan['auto_renew'],
        'nextRenewalOverride': plan['custom_date'] if plan['auto_renew'] else '',
        'endDate': plan['custom_date'] if not plan['auto_renew'] else '',
    } for plan in plans]
    result = subprocess.run(['node', '-e', node, str(javis)], encoding='utf-8',
                            input=json.dumps({'plans': records, 'day': day}),
                            capture_output=True, check=True, timeout=10)
    return json.loads(result.stdout)


def check(exe, scanner, javis, root):
    _, env = roots_and_settings(root)
    profile = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'subscriptions.json'
    plans = [
        draft('codex', 'Personal', '20.00', '2025-01-31'),
        draft('claude', 'Annual', '240.00', '2024-02-29', interval='year'),
        draft('claude', 'Quarterly', '900.00', '2025-01-15', currency='HKD', count=3),
        draft('codex', 'Ended in April', '30.00', '2026-01-31', auto_renew=False,
              custom_date='2026-04-30'),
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
                if at >= started and payload['event'] == 'subscriptions':
                    return {**payload, 'elapsed_ms': round((at-started)*1000, 1)}
            raise AssertionError(f'No subscriptions event for {command.split()[0]}')

        def date_case(case, day):
            observed = get('subscriptions ' + day)
            mapped = reference(javis, plans, day)
            assert observed['error'] is None, observed
            rows = observed['rows']
            assert [row['price'] for row in rows] == expected_prices, rows
            assert [row['account'] for row in rows] == [plan['account'] for plan in plans]
            dates = [{key: row[key] for key in ('next_renewal', 'ends')} for row in rows]
            assert dates == mapped['dates'], (case, dates, mapped['dates'])
            assert math.isclose(observed['monthly_usd'], mapped['monthly_usd'], abs_tol=1e-10)
            observations.append({'scenario': case, 'date': day, 'windows': observed,
                                 'reference': mapped})

        if restart:
            date_case('saved plan price, renewal and end date after restart', '2026-04-30')
        else:
            get('subscriptions 2026-02-28')
            for item in plans:
                response = get('save-subscription new ' + json.dumps(item))
                assert response['error'] is None, response
            date_case('February month end and leap-year annual anchor', '2026-02-28')
            date_case('original day after the short month', '2026-03-01')
            plans[0]['custom_date'] = '2026-03-03'
            plans[1]['price'] = '239.99'
            expected_prices[1] = '$239.99 USD'
            for index in (0, 1):
                response = get(f'save-subscription {index} ' + json.dumps(plans[index]))
                assert response['error'] is None, response
            date_case('one-off renewal override', '2026-03-01')
            date_case('expired override returns to original day', '2026-03-04')
            date_case('quarterly charge due today', '2026-04-15')
            date_case('end boundary excludes cancelled plan from monthly total', '2026-04-30')
            date_case('leap day restored when available', '2028-02-01')
            for name, invalid in (
                ('duplicate provider and account', plans[0]),
                ('invalid date', {**plans[0], 'account': 'Bad date', 'first_charge': '2026-02-30'}),
                ('fractional zero-decimal currency', {**plans[0], 'account': 'Bad price',
                                                      'currency': 'JPY', 'price': '3000.01'}),
            ):
                response = get('save-subscription new ' + json.dumps(invalid))
                assert response['error'] is not None, response
                assert [row['price'] for row in response['rows']] == expected_prices
                observations.append({'scenario': name, 'windows': response})
            original = profile.read_bytes()
            newer = json.loads(original)
            newer[0]['hundredths'] = 5500
            replacement = json.dumps(newer).encode('utf-8')
            with_extra_field = json.loads(original)
            with_extra_field[0]['note'] = 'generated field from a newer version'
            for name, on_disk in (
                ('externally changed file stays intact', replacement),
                ('unreadable file stays intact', b'invalid subscription data'),
                ('unknown saved field stays intact', json.dumps(with_extra_field).encode('utf-8')),
            ):
                profile.write_bytes(on_disk)
                response = get('save-subscription 0 ' + json.dumps({**plans[0], 'price': '61.00'}))
                assert response['error'] is not None, response
                assert [row['price'] for row in response['rows']] == expected_prices
                assert profile.read_bytes() == on_disk
                observations.append({'scenario': name, 'windows': response})
            profile.write_bytes(original)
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
