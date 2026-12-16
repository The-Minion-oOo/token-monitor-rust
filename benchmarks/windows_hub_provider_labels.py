"""Replay shared labels and order for generated provider accounts across both Hubs."""

import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import platform
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, repeat_until, roots_and_settings, send_command
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import sha
from windows_hub_codex_labels import HubFixture
from windows_saved_hubs import after_event, quit_client, saved


def fixture_keys(reference, provider, inputs):
    program = """
const { hashKey } = require(process.argv[1]);
const inputs = JSON.parse(process.argv[3]);
console.log(JSON.stringify(inputs.map((args) => hashKey(process.argv[2], ...args))));
"""
    return json.loads(subprocess.check_output(
        ['node', '-e', program, str(reference / 'src/shared/hashKey.js'), provider, json.dumps(inputs)],
        encoding='utf-8', timeout=10,
    ))


def qoder_fixture_keys(reference, fixture):
    program = """
const assert = require('node:assert/strict');
const { fetchQoderLimits } = require(process.argv[1]);
const [personal, team] = JSON.parse(process.argv[2]).map((account) => account.quota);
const withoutId = { ...personal };
delete withoutId.userId;
async function key(site, own, label, usedPercent) {
    const result = await fetchQoderLimits({ qoderSite: site, qoderCookie: 'session=fixture' }, {
        env: {},
        fetch: async (url) => {
            switch (new URL(url).pathname) {
            case '/api/v2/me/usages/big_model_credits':
                return { ok: true, status: 200, json: async () => own };
            case '/api/v1/me/organization-shared-usages/big_model_credits':
                return { ok: true, status: 200, json: async () => team };
            case '/api/v1/me/userplan':
                return { ok: false, status: 404 };
            default:
                throw new Error('Unexpected fixture route');
            }
        }
    });
    assert.equal(result.status, 'ok');
    assert.equal(result.region, site);
    assert.equal(result.accountKeyPortable, true);
    assert.equal(result.windows.find((window) => window.label === label).usedPercent, usedPercent);
    return result.accountKey;
}
Promise.all([key('global', personal, 'Credits', 25), key('cn', withoutId, 'Team credits', 20)])
    .then((keys) => console.log(JSON.stringify(keys)))
    .catch((error) => { console.error(error); process.exitCode = 1; });
"""
    source = reference / 'src/shared/providers/qoder/limits.js'
    return json.loads(subprocess.check_output(
        ['node', '-e', program, str(source), json.dumps(fixture['qoder'])],
        encoding='utf-8', timeout=10,
    ))


def sub2api_fixture_keys(reference, fixture):
    program = """
const assert = require('node:assert/strict');
const { fetchThirdPartyLimits } = require(process.argv[1]);
const accounts = JSON.parse(process.argv[2]);
async function key(account, accessToken) {
    const resolved = [];
    const [result] = await fetchThirdPartyLimits({ thirdPartyProfiles: {
        'Fixture account': { adapter: 'sub2api', baseUrl: account.server, accessToken }
    } }, {
        env: {},
        fetch: async (url) => {
            const path = new URL(url).pathname;
            if (path.endsWith('/api/v1/auth/me')) {
                return { ok: true, status: 200, json: async () => account.quota };
            }
            if (path.endsWith('/api/v1/usage/stats') || path.endsWith('/api/v1/usage/dashboard/stats')) {
                return { ok: false, status: 404 };
            }
            throw new Error('Unexpected fixture route');
        },
        onThirdPartyAccountKeyResolved: ({ accountKey }) => resolved.push(accountKey)
    });
    assert.equal(result.status, 'ok');
    assert.deepEqual(resolved, [result.accountKey]);
    return result.accountKey;
}
Promise.all(accounts.map((account) => key(account, 'fixture-token')))
    .then(async (keys) => {
        assert.equal(await key(accounts[0], 'rotated-token'), keys[0]);
        console.log(JSON.stringify(keys));
    })
    .catch((error) => { console.error(error); process.exitCode = 1; });
"""
    source = reference / 'src/shared/providers/thirdparty/limits.js'
    return json.loads(subprocess.check_output(
        ['node', '-e', program, str(source), json.dumps(fixture['sub2api'])],
        encoding='utf-8', timeout=10,
    ))


def workbuddy_fixture_keys(reference, fixture):
    program = """
const assert = require('node:assert/strict');
const { fetchWorkbuddyLimits } = require(process.argv[1]);
const bodies = JSON.parse(process.argv[2]);
async function check(realm, quota, token) {
    const expected = realm === 'cn'
        ? 'https://copilot.tencent.com/v2/billing/meter/get-user-resource'
        : 'https://www.workbuddy.ai/billing/meter/get-user-resource';
    const result = await fetchWorkbuddyLimits({ workbuddyRealm: realm, workbuddyAccessToken: token }, {
        env: {},
        fetch: async (url, request) => {
            assert.equal(url, expected);
            assert.equal(request.method, 'POST');
            assert.equal(request.headers.Authorization, 'Bearer ' + token);
            return { ok: true, status: 200, json: async () => quota };
        }
    });
    assert.equal(result.status, 'ok');
    assert.equal(result.windows[0].usedPercent, 40);
    return result.accountKey;
}
Promise.all(['cn', 'ai'].map((realm, index) => check(realm, bodies[index], 'fixture-token')))
    .then(async (keys) => {
        assert.equal(await check('cn', bodies[0], 'rotated-token'), keys[0]);
        assert.equal(await check('ai', bodies[1], 'rotated-token'), keys[1]);
        console.log(JSON.stringify(keys));
    })
    .catch((error) => { console.error(error); process.exitCode = 1; });
"""
    source = reference / 'src/shared/providers/workbuddy/limits.js'
    return json.loads(subprocess.check_output(
        ['node', '-e', program, str(source), json.dumps(fixture['workbuddy'])],
        encoding='utf-8', timeout=10,
    ))


def commandcode_fixture_keys(reference, fixture):
    program = """
const assert = require('node:assert/strict');
const { fetchCommandcodeLimits, isCommandcodeServerAccountKey } = require(process.argv[1]);
const accounts = JSON.parse(process.argv[2]);

async function key(account, session) {
    const values = { commandcodeCookie: 'commandcode_prod_.session_token=' + session };
    const result = await fetchCommandcodeLimits(values, {
        env: {},
        fetch: async (url, request) => {
            const endpoint = new URL(url);
            assert.equal(endpoint.origin, 'https://api.commandcode.ai');
            assert.equal(request.headers.Cookie, values.commandcodeCookie);
            const payload = {
                '/internal/billing/credits': account.quota,
                '/internal/billing/subscriptions': account.subscription,
            }[endpoint.pathname];
            assert.ok(payload);
            return { ok: true, status: 200, json: async () => payload };
        }
    });
    assert.equal(result.status, 'ok');
    assert.ok(isCommandcodeServerAccountKey(result.accountKey, values));
    assert.deepEqual(result.windows.slice(0, 2).map(window => window.usedPercent), [25, 35]);
    return result.accountKey;
}

Promise.all(accounts.map((account) => key(account, 'fixture-session')))
    .then(async (keys) => {
        const changed = structuredClone(accounts[0]);
        changed.subscription.data.id = 'fixture-new-subscription';
        changed.subscription.data.planId = 'fixture-new-plan';
        assert.equal(await key(changed, 'fixture-rotated-session'), keys[0]);
        console.log(JSON.stringify(keys));
    })
    .catch((error) => { console.error(error); process.exitCode = 1; });
"""
    source = reference / 'src/shared/providers/commandcode/limits.js'
    return json.loads(subprocess.check_output(
        ['node', '-e', program, str(source), json.dumps(fixture['commandcode'])],
        encoding='utf-8', timeout=10,
    ))


def factory_fixture_keys(reference, fixture):
    program = r"""
const assert = require('node:assert/strict');
const { fetchFactoryLimits } = require(process.argv[1]);
const rows = JSON.parse(process.argv[2]);
const now = () => Date.parse('2026-12-16T18:00:00Z');
async function identity(row, token) {
    const routes = [];
    const result = await fetchFactoryLimits({ factoryApiKey: token }, {
        now,
        fetch: async (url, request) => {
            const endpoint = new URL(url);
            assert.equal(endpoint.origin, 'https://api.factory.ai');
            assert.equal(request.headers.Authorization, 'Bearer ' + token);
            routes.push(endpoint.pathname);
            const responses = {
                '/api/app/auth/me': row.profile,
                '/api/billing/limits': row.quota
            };
            assert.ok(responses[endpoint.pathname]);
            return { ok: true, json: async () => responses[endpoint.pathname] };
        }
    });
    assert.deepEqual(routes, ['/api/app/auth/me', '/api/billing/limits']);
    assert.equal(result.status, 'ok');
    assert.equal(result.windows.length, 1);
    assert.equal(result.windows[0].usedPercent, row.quota.limits.standard.fiveHour.usedPercent);
    return result.accountKey;
}
(async () => {
    const keys = [
        await identity(rows[0], 'factory-east-fixture'),
        await identity(rows[1], 'factory-west-fixture')
    ];
    assert.equal(await identity(rows[0], 'factory-east-rotated'), keys[0]);
    console.log(JSON.stringify(keys));
})().catch((error) => { console.error(error); process.exitCode = 1; });
"""
    source = reference / 'src/shared/providers/factory/limits.js'
    return json.loads(subprocess.check_output(
        ['node', '-e', program, str(source), json.dumps(fixture['factory'])],
        encoding='utf-8', timeout=10,
    ))


def replay(args, root, mode, fixture, keys, private):
    hub = HubFixture(args, root / 'hub', mode)
    client_root = root / 'client'
    _, env = roots_and_settings(client_root)
    launch = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
    journal = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-account-label-edits.json'
    first_key, second_key = keys
    first_label, second_label, edited_label, position = (
        ('Coding workspace', 'Agent workspace', 'Agent desktop', 2)
        if args.provider == 'volcengine'
        else ('East workspace', 'West workspace', 'West desktop', 1)
    )
    if args.provider == 'commandcode':
        position = 4  # Four Rust meters belong to the first account.
    clear_label = args.provider != 'volcengine'
    untouched = {'labels': {'fixture-other-account': 'Other workspace'}, 'order': []}

    def hub_value(order, label=second_label):
        return {
            'notion': untouched,
            args.provider: {'labels': {first_key: first_label, second_key: label}, 'order': order},
        }

    def load_cards(client, events, labels):
        mark = time.perf_counter()
        send_command(client, 'tool-accounts ' + json.dumps(fixture))
        after_event(events, mark, 'toolaccountcards', {'cards': labels})

    def first(client):
        events = RenderEvents(client)
        with hub.running():
            hub.write(hub_value([second_key, first_key]))
            mark, _, _ = saved(client, events, 'save', id=None, name='Shared accounts',
                                address=hub.address, secret=hub.secret)
            after_event(events, mark, 'hubclient', {'status': 'connected', 'profile': 1})
            load_cards(client, events, [second_label, first_label])
            subprocess.run(launch, env=env, stdin=subprocess.DEVNULL, capture_output=True,
                           timeout=5, check=True)

            mark = time.perf_counter()
            hub.write(hub_value([first_key, second_key]))
            after_event(events, mark, 'toolaccountcards', {'cards': [first_label, second_label]})
            mark = time.perf_counter()
        after_event(events, mark, 'hubclient', {'status': 'reconnecting', 'profile': 1})
        mark = time.perf_counter()
        send_command(client, 'hub-tool-label ' + json.dumps([position, edited_label]))
        after_event(events, mark, 'hubaccountlabel', {'status': 'queued'})
        raw = journal.read_text(encoding='utf-8')
        assert f'{args.provider}/{second_key}' in raw
        for value in (*private, hub.secret, hub.address):
            assert value not in raw
        quit_client(client)

    def restarted(client):
        events = RenderEvents(client)
        order = [first_key, second_key]
        repeat_until(lambda: (hub.document()['value'] == hub_value(order, edited_label)) or None,
                     'the scoped offline label', client, timeout=30)
        load_cards(client, events, [first_label, edited_label])
        if clear_label:
            send_command(client, 'hub-tool-label ' + json.dumps([position, '']))
            repeat_until(lambda: (hub.document()['value'] == hub_value(order, '')) or None,
                         'the explicit label clear', client, timeout=30)
        quit_client(client)

    run_app(client_root, env, launch, first, rust=True)
    with hub.running():
        run_app(client_root, env, launch, restarted, rust=True)
    report = {'stock_keys_matched': True, 'live_plan_order_applied': True,
              'scoped_label_replayed_after_restart': True, 'other_provider_preserved': True,
              'shared_profile_has_one_writer': True}
    if clear_label:
        report['explicit_clear'] = True
    return report


def provider_fixture(provider):
    if provider == 'factory':
        source = Path(__file__).with_name('tool_quota_fixtures.json')
        sampled = json.loads(source.read_text(encoding='utf-8'))['factory']
        quota = {
            'usesTokenRateLimitsBilling': True, 'hasActiveSubscription': True,
            'limits': {'standard': {'fiveHour': sampled['limits']['standard']['fiveHour']}},
        }
        east, west = 'fixture-factory-east', 'fixture-factory-west'
        accounts = [
            {'quota': quota, 'profile': {'userProfile': {'id': east}}},
            {'quota': quota, 'profile': {'userProfile': {'workosUser': {'id': west}}}},
        ]
        return {'factory': accounts}, None, (
            east, west, 'factory-east-fixture', 'factory-east-rotated',
            'factory-west-fixture', 'factory-fixture-key',
        )
    if provider == 'commandcode':
        source = Path(__file__).with_name('dashboard_quota_fixtures.json')
        quota = json.loads(source.read_text(encoding='utf-8'))['commandcode']
        east, west = 'fixture-command-user-east', 'fixture-command-user-west'
        accounts = [
            {'quota': quota, 'subscription': {'success': True, 'data': {
                'planId': 'fixture-plan-a', 'id': 'fixture-east-subscription',
                'userId': east, 'metadata': {'commandCodeUserId': east},
            }}},
            {'quota': quota, 'subscription': {'success': True, 'data': {
                'plan_id': 'fixture-plan-b', 'id': 'fixture-west-subscription',
                'user_id': west,
            }}},
        ]
        return {'commandcode': accounts}, None, (
            east, west, 'fixture-east-subscription', 'fixture-west-subscription',
            'fixture-session', 'fixture-rotated-session', 'fixture-command',
        )
    if provider == 'workbuddy':
        source = Path(__file__).with_name('workbuddy_quota_fixture.json')
        quota = json.loads(source.read_text(encoding='utf-8'))
        return {'workbuddy': [quota, quota]}, None, (
            'fixture-user', 'fixture-token', 'rotated-token', 'workbuddy-fixture-token',
        )
    if provider == 'thirdparty':
        source = Path(__file__).with_name('third_party_quota_fixtures.json')
        quota = json.loads(source.read_text(encoding='utf-8'))['sub2api']
        account = '000123450987654321'
        quota['data']['id'] = account
        servers = [
            'https://QUOTA.example.invalid:8443/east/V1/',
            'https://quota.example.invalid:9443/west',
        ]
        return {'sub2api': [dict(server=server, quota=quota) for server in servers]}, None, (
            account, account.lstrip('0'), *servers, 'https://quota.example.invalid:8443/east',
            'fixture-token', 'rotated-token', 'fixture-key',
        )
    if provider == 'qoder':
        source = Path(__file__).with_name('qoder_quota_fixtures.json')
        quotas = json.loads(source.read_text(encoding='utf-8'))
        user = 'user-1'
        quotas['personal']['userId'] = user
        quotas['team']['data']['user_id'] = user
        accounts = [
            {'url': 'https://qoder.com/api/v2/me/usages/big_model_credits',
             'quota': quotas['personal']},
            {'url': 'https://qoder.com.cn/api/v1/me/organization-shared-usages/big_model_credits',
             'quota': quotas['team']},
        ]
        return {'qoder': accounts}, None, (user, 'session=fixture')
    if provider == 'zaiteam':
        source = Path(__file__).with_name('coding_plan_quota_fixtures.json')
        quota = json.loads(source.read_text(encoding='utf-8'))['glm_team']
        inputs = [('fixture-organization', f'fixture-{project}') for project in ('east', 'west')]
        projects = [dict(organization=org, project=project, quota=quota) for org, project in inputs]
        return {'projects': projects}, inputs, {value for pair in inputs for value in pair}
    source = Path(__file__).with_name('cloud_quota_fixtures.json')
    fixture = json.loads(source.read_text(encoding='utf-8'))['volcengine']
    reset = datetime.now(timezone.utc) + timedelta(days=1)
    for item in fixture['items']:
        for period in item['periods']:
            if 'reset_at' in period:
                period['reset_at'] = reset.isoformat()
    viewer = fixture['viewer']
    account, user, region = (viewer[key] for key in ('account_id', 'user_id', 'region'))
    inputs = [('arkcli', account, user, region, plan) for plan in ('coding-plan', 'agent-plan')]
    return fixture, inputs, (account, user)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ('exe', 'scanner', 'reference', 'output'):
        parser.add_argument(f'--{option}', type=Path, required=True)
    parser.add_argument('--provider', choices=('volcengine', 'zaiteam', 'qoder', 'thirdparty', 'workbuddy', 'commandcode', 'factory'),
                        default='volcengine')
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    args = parser.parse_args()
    for option in ('exe', 'scanner', 'reference'):
        setattr(args, option, getattr(args, option).resolve(strict=True))
    expected_scanner = ('b918e0aba9354280cc01b0a9400bcf02c2e0dc7bc8eb2696bda24e334c6d3c37'
                        if args.provider in ('commandcode', 'factory') else SCANNER_SHA256)
    assert sha(args.scanner) == expected_scanner
    fixture, inputs, private = provider_fixture(args.provider)
    if args.provider == 'qoder':
        keys = qoder_fixture_keys(args.reference, fixture)
    elif args.provider == 'thirdparty':
        keys = sub2api_fixture_keys(args.reference, fixture)
    elif args.provider == 'workbuddy':
        keys = workbuddy_fixture_keys(args.reference, fixture)
    elif args.provider == 'commandcode':
        keys = commandcode_fixture_keys(args.reference, fixture)
    elif args.provider == 'factory':
        keys = factory_fixture_keys(args.reference, fixture)
    else:
        keys = fixture_keys(args.reference, args.provider, inputs)
    assert len(set(keys)) == 2
    with tempfile.TemporaryDirectory(prefix='token-monitor-provider-labels-') as temp:
        root = Path(temp)
        results = {
            mode: replay(args, root / mode, mode, fixture, keys, private)
            for mode in ('rust', 'javis')
        }
    assert results['rust'] == results['javis']
    proof = {**results, 'app_exe_sha256': sha(args.exe), 'scanner_sha256': sha(args.scanner),
             'reference_hub_sha256': sha(args.reference / 'src/hub/server.js'),
             'windows_build': platform.version()}
    if args.provider == 'qoder':
        proof['reference_qoder_sha256'] = sha(args.reference / 'src/shared/providers/qoder/limits.js')
    if args.provider == 'thirdparty':
        proof['reference_thirdparty_sha256'] = sha(args.reference / 'src/shared/providers/thirdparty/limits.js')
    if args.provider == 'commandcode':
        proof['reference_commandcode_sha256'] = sha(args.reference / 'src/shared/providers/commandcode/limits.js')
    if args.provider == 'factory':
        proof['reference_factory_sha256'] = sha(args.reference / 'src/shared/providers/factory/limits.js')
    if args.provider == 'workbuddy':
        proof['reference_workbuddy_sha256'] = sha(args.reference / 'src/shared/providers/workbuddy/limits.js')
    args.output.write_text(json.dumps(proof, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results))


if __name__ == '__main__':
    main()
