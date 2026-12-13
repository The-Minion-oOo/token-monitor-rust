"""Verify Windows top-up ledgers, provider value, and reported Codex credits."""

import argparse
from datetime import datetime, timedelta
import hashlib
import json
import math
import os
from pathlib import Path
from queue import Empty
import shutil
import subprocess
import tempfile
import time
import uuid

from windows_activity import run_app
from windows_baseline import RenderEvents, claude_turn, json_lines, roots_and_settings, send_command
from windows_model_pricing import fixture, settings
from windows_quota_history import mock_codex


def reference(javis, today, codex_usage, payload):
    node = """
const fs = require('node:fs');
const path = require('node:path');
const root = process.argv[1];
const model = require(path.join(root, 'src/shared/subscriptionDisplay.js'));
const currency = require(path.join(root, 'src/shared/currency.js'));
const {mapCodexRateLimitsToProvider} = require(path.join(root, 'src/shared/providers/codex/limits.js'));
const data = JSON.parse(fs.readFileSync(0, 'utf8'));
const plan = model.normalizeSubscription({provider:'codex', amountMinor:4000,
    interval:'month', startDate:data.today});
const ledger = model.normalizeSubscription({provider:'codex', kind:'topup', currency:'USD',
    topUps:[{date:data.today, amountMinor:2000}, {date:data.previous, amountMinor:10000}]});
const paid = model.providerRollup([plan, ledger], 'codex', currency, data.today).monthlyUsd;
const credits = mapCodexRateLimitsToProvider(data.payload).windows.find(row => row.metric === 'credits');
console.log(JSON.stringify({totalMinor:model.topUpTotalMinor(ledger), monthMinor:model.topUpMonthMinor(ledger,data.today),
    paid, multiple:model.valueMultiple(paid,data.usage), credits:credits || null}));
"""
    previous = today.replace(day=1) - timedelta(days=1)
    encoded = json.dumps(dict(today=str(today), previous=str(previous), usage=codex_usage, payload=payload))
    process = subprocess.run(['node', '-e', node, str(javis)], input=encoded, encoding='utf-8',
                             capture_output=True, timeout=10, check=True)
    return json.loads(process.stdout)


def check(exe, scanner, javis, root):
    today = datetime.now().date()
    previous = today.replace(day=1) - timedelta(days=1)
    following = (today.replace(day=1) + timedelta(days=32)).replace(day=1)
    profile, env = roots_and_settings(root)
    fixture(root)
    settings(root, profile, True)
    mock_codex(root)
    scanner_copy = Path(shutil.copy2(scanner, root / 'tokscale.exe'))
    env['PATH'] = str(root) + os.pathsep + env['PATH']
    codex_home = Path(env['CODEX_HOME'])
    observations = {}
    credits_payload = {'rateLimits': {'credits': {'hasCredits': True, 'balance': '12.50'}}}

    def mock_reply(payload):
        identity = {'account': {'type': 'chatgpt', 'email': 'fixture@example.invalid'},
                    'userId': 'fixture-user', 'workspaceRouting': {'chatgptAccountId': 'fixture-workspace'}}
        rows = [{}, payload, identity, identity]
        (codex_home / 'mock-quota-replies.txt').write_text(
            ''.join(json.dumps({'id': i, 'result': row}) + '\n' for i, row in enumerate(rows, 1)),
            encoding='utf-8',
        )

    def collect(process, restart):
        events = RenderEvents(process)

        def get(command, name='topups', predicate=lambda _: True):
            started = time.perf_counter()
            send_command(process, command)
            deadline = started + 15
            while time.perf_counter() < deadline:
                try:
                    item = events.events.get(timeout=max(0.01, deadline-time.perf_counter()))
                except Empty:
                    break
                if isinstance(item, Exception):
                    raise item
                at, payload = item
                if at >= started and payload['event'] == name and predicate(payload):
                    return {**payload, 'elapsed_ms': round((at-started)*1000, 1)}
            raise AssertionError(f'Expected {name} event after {command}')

        def add(tool, account, amount, when, currency='USD', kind='topUp', index='new'):
            payload = dict(tool=tool, account=account, amount=amount, day=str(when),
                           currency=currency, kind=kind)
            result = get(f'save-top-up {index} ' + json.dumps(payload))
            assert result['error'] is None, result
            return result

        def latest(predicate):
            deadline = time.perf_counter() + 40
            while time.perf_counter() < deadline:
                current = get('top-ups ' + str(today))
                if predicate(current):
                    return current
                time.sleep(0.12)
            raise AssertionError(f'Expected current-month estimate, got {current}')

        if restart:
            result = get('top-ups ' + str(today))
            codex = next(row for row in result['accounts'] if row['tool'] == 'codex')
            assert codex['summary'] == {'total': 12000, 'month': 2000, 'balance': [str(today), 0]}
            observations['ledger after restart'] = result
        else:
            plan = dict(tool='codex', account='Personal', name='', currency='USD', price='40',
                        interval='month', count=1, first_charge=str(today), auto_renew=True,
                        custom_date='')
            get('save-subscription new ' + json.dumps(plan), 'subscriptions')
            add('codex', 'Personal', '100', previous)
            add('codex', 'Personal', '20', today)
            add('codex', 'Personal', '18', today, kind='balance')
            add('codex', 'Personal', '0', today, kind='balance')
            add('claude', 'Work', '1000', today, currency='HKD')
            add('claude', 'Work', '100', today, kind='balance')
            ready = latest(lambda row: all(expense['multiple'] is not None for expense in row['expenses']))
            codex = next(row for row in ready['accounts'] if row['tool'] == 'codex')
            check_ref = reference(javis, today, 0.00124, credits_payload)
            assert codex['summary'] == {'total': check_ref['totalMinor'],
                                        'month': check_ref['monthMinor'], 'balance': [str(today), 0]}
            codex_value, claude_value = ready['expenses']
            assert math.isclose(codex_value['api_cost_usd'], 0.00124, abs_tol=1e-12)
            assert math.isclose(codex_value['multiple'], check_ref['multiple'], abs_tol=1e-12)
            assert math.isclose(codex_value['monthly_plans_usd'] + codex_value['month_topups_usd'],
                                check_ref['paid'], abs_tol=1e-12)
            assert math.isclose(claude_value['month_topups_usd'], 1000/7.8, abs_tol=1e-12)
            assert len([row for row in ready['accounts'] if row['tool'] == 'claude']) == 2
            observations['this month'] = ready
            observations['pinned Javis reference'] = check_ref

            offline = scanner_copy.with_suffix('.off')
            for attempt in range(10):
                try:
                    scanner_copy.replace(offline)
                    break
                except PermissionError:
                    if attempt == 9:
                        raise
                    time.sleep(0.1)
            try:
                send_command(process, 'refresh')
                failed_scan = latest(lambda row: all(expense['api_cost_usd'] is None for expense in row['expenses']))
                assert all(expense['multiple'] is None for expense in failed_scan['expenses'])
                observations['failed scan hides previous estimates'] = failed_scan
            finally:
                offline.replace(scanner_copy)
            send_command(process, 'refresh')
            latest(lambda row: all(expense['multiple'] is not None for expense in row['expenses']))

            following_month = get('top-ups ' + str(following))
            assert all(row['summary']['month'] == 0 for row in following_month['accounts'])
            assert all(row['multiple'] is None for row in following_month['expenses'])
            observations['next month'] = following_month

            mock_reply(credits_payload)
            credit = get('codex-limits', 'codexlimits', lambda row: row['status'] == 'current')
            assert credit['rows'] == ['Codex reported credits', f"{check_ref['credits']['remaining']} credits"]
            observations['reported credits'] = credit
            mock_reply({'rateLimits': {'credits': {'unlimited': True}}})
            free = get('codex-limits', 'codexlimits', lambda row: row['status'] == 'current')
            assert free['rows'] == ['Codex reported credits', 'Unlimited']
            observations['unlimited credits'] = free
            mock_reply({'rateLimits': {'credits': {'balance': '-1'}}})
            invalid = get('codex-limits', 'codexlimits', lambda row: row['status'] == 'empty')
            assert invalid['rows'] == []
            observations['invalid credits are omitted'] = invalid

            # Add one unpriced Claude record within the same month. Wait for the
            # renderer to use the new complete month, then require a Codex-only ratio.
            unknown = str(uuid.uuid4())
            stamp = datetime.now().astimezone()
            row = claude_turn(stamp, unknown, 1)
            row['message']['model'] = 'fixture-unknown-model-with-no-rates'
            json_lines(root / 'home/.claude/projects/benchmark' / f'{unknown}.jsonl', [row])
            send_command(process, 'refresh')
            partial = latest(lambda row: row['expenses'][0]['multiple'] is not None
                             and row['expenses'][1]['api_cost_usd'] is None)
            assert partial['expenses'][1]['multiple'] is None
            observations['incomplete pricing'] = partial

        send_command(process, 'quit')
        assert process.wait(timeout=10) == 0

    command = [exe, '--benchmark', '--scanner', scanner_copy]
    run_app(root, env, command, lambda process: collect(process, False), rust=True)
    run_app(root, env, command, lambda process: collect(process, True), rust=True)
    if datetime.now().date() != today:
        raise AssertionError('The Windows date changed during the fixture')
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
    with tempfile.TemporaryDirectory(prefix='token-monitor-top-ups-') as temp:
        observations = check(exe, scanner, javis, Path(temp))
    with exe.open('rb') as artifact:
        result = {'exe_sha256': hashlib.file_digest(artifact, 'sha256').hexdigest(),
                  'observations': observations}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f'Verified {len(observations)} Windows top-up and usage-value checks.')


if __name__ == '__main__':
    main()
