'use strict';

// Runs the subscription client of a pinned Javis checkout against a Rust Hub on this computer.

const assert = require('node:assert/strict');
const path = require('node:path');

const [reference, address] = process.argv.slice(2);
const base = new URL(address);
assert.equal(base.protocol, 'http:');
assert.equal(base.hostname, '127.0.0.1');
assert.equal(base.pathname, '/');
const secret = process.env.TOKEN_MONITOR_FIXTURE_UPLOAD_SECRET;
assert.ok(secret);
const load = (file) => require(path.join(reference, file));
const { createDesktopSubscriptions } = load('src/electron/subscriptions/runtime.mts');
const display = load('src/shared/subscriptionDisplay.js');
const currency = load('src/shared/currency.js');
const icon = load('tests/fixtures/subscriptionIcon.js');

const normalize = (list) => display.normalizeSubscriptions(list, { currencyApi: currency });
const text = (value) => JSON.stringify(value);
const ids = (list) => list.map((record) => record.id);
const plan = (id, more) => ({
    id, provider: 'codex', planName: 'Plus', amountMinor: 2000, currency: 'USD',
    startDate: '2026-01-31', updatedAt: '2026-02-01T00:00:00.000Z', ...more,
});

// Everything a record can hold, and input that Javis has to clean.
const records = [
    plan('current', { periods: [
        { id: 'a', planName: ' Plus ', amountMinor: 2000, currency: 'usd', startDate: '2026-01-31' },
        { id: 'b', planName: 'Pro', amountMinor: 20000, currency: 'EUR', interval: 'year',
            intervalCount: 2, startDate: '2026-04-15', nextRenewalOverride: '2028-05-01' },
    ] }),
    plan('bound', { provider: ' Claude ', bindingMode: 'account', autoRenew: false,
        binding: { profileName: 'Work', accountKey: 'key', accountEmail: 'Me@Example.com' } }),
    plan('ended', { endDate: '2026-06-30', note: 'x'.repeat(5000) }),
    plan('custom', { provider: 'custom', customName: ' Midjourney ', customColor: '#AABBCC',
        customIcon: icon, customIconMonochrome: true, customAccountName: 'Personal' }),
    { id: 'credit', provider: 'kimi', kind: 'topup', currency: 'CNY',
        updatedAt: '2026-02-03T00:00:00.000Z', topUps: [
        { id: '1', date: '2026-01-02', amountMinor: 10000 },
        { id: '2', date: '2026-02-02', amountMinor: 20000, creditAmountMinor: 2500,
            creditCurrency: 'USD', note: 'Bonus' },
    ] },
    plan('messy', { amountMinor: '1999.5', intervalCount: 99, endDate: '2020-01-01', junk: { a: 1 } }),
    plan('', { planName: 'Nameless' }),
    null, 'text', { id: 'empty' }, plan('current'),
];

function client(subscriptions) {
    const state = {
        settings: {
            hubMode: 'client', subscriptions: normalize(subscriptions), subscriptionsCacheHub: '',
            subscriptionsOrphaned: { hubUrl: '', records: [] },
        },
    };
    state.api = createDesktopSubscriptions({
        effectiveHubConfig: () => ({ url: base.href, secret }), getSettings: () => state.settings,
        embeddedHub: () => null, cloudRuntime: () => null,
        fetchFromHub: (url, init) => fetch(url, { ...init, redirect: 'error' }),
        saveSettings: () => true, refreshBusinessData() {}, pushSettingsToRenderer() {},
    });
    return state;
}

async function call(route, method = 'GET', body) {
    const response = await fetch(new URL(route, base), {
        method, redirect: 'error', body: body && JSON.stringify(body),
        headers: { 'authorization': 'Bearer ' + secret, 'content-type': 'application/json' },
    });
    return { status: response.status, data: await response.json() };
}

async function run() {
    const read = async () => (await call('/api/subscriptions')).data;
    assert.deepEqual(await read(), { ok: true, version: 2, updatedAt: '', subscriptions: [] });

    // The Rust Hub cleans a record as Javis does. An id that is missing gets a new one.
    let stored = (await call('/api/v2/subscriptions', 'PUT', {
        subscriptions: records, baseUpdatedAt: '',
    })).data;
    const expected = normalize(records);
    const nameless = expected.findIndex((record) => !ids(records.filter(Boolean)).includes(record.id));
    expected[nameless].id = stored.subscriptions[nameless].id;
    expected.forEach((record, at) => assert.equal(text(stored.subscriptions[at]), text(record)));
    assert.equal(stored.subscriptions.length, expected.length);
    assert.equal(text(normalize(stored.subscriptions)), text(stored.subscriptions));
    stored = (await call('/api/v2/subscriptions', 'PUT', {
        subscriptions: [], baseUpdatedAt: stored.updatedAt,
    })).data;
    assert.deepEqual(stored.subscriptions, []);

    // A Javis device never fills a list that was cleared. It keeps its records and asks.
    const first = client(expected);
    assert.equal(await first.api.refresh({ seedFromLocal: true }), true);
    assert.deepEqual(first.api.read(), []);
    assert.equal(text(first.api.snapshot().subscriptionsOrphaned), text(first.settings.subscriptionsOrphaned.records));
    assert.equal(first.api.snapshot().subscriptionsOrphaned.length, expected.length);
    await first.api.editor.decide(first.api.currentHubIdentity(), 'adopt');
    assert.deepEqual(first.api.snapshot().subscriptionsOrphaned, []);
    assert.equal(text((await read()).subscriptions), text(expected));

    // The same records on another device need no decision.
    const second = client(expected);
    await second.api.refresh({ seedFromLocal: true });
    assert.deepEqual(second.api.snapshot().subscriptionsOrphaned, []);
    assert.equal(text(second.api.read()), text(expected));

    // The first change wins, and the other device sees it at once.
    const save = (device, list) => {
        const shown = device.api.snapshot();
        return device.api.editor.save(list, { hub: shown.hub, updatedAt: shown.subscriptionsUpdatedAt });
    };
    const versions = [(await read()).updatedAt];
    await save(first, expected.slice(1));
    versions.push((await read()).updatedAt);
    await assert.rejects(save(second, []), { code: 'stale_write' });
    assert.equal(text(second.api.read()), text(expected.slice(1)));
    await save(second, []);
    versions.push((await read()).updatedAt);
    assert.deepEqual((await read()).subscriptions, []);
    assert.ok(versions.every((version, at) => !at || version > versions[at - 1]));

    const old = await call('/api/subscriptions', 'PUT', { subscriptions: [], baseUpdatedAt: versions[2] });
    assert.equal(old.status, 426);
    assert.equal(old.data.error, 'client_outdated');
    return { records: expected.length, versions: versions.length + 2 };
}

run().then((result) => console.log(JSON.stringify(result)), (error) => {
    console.error(error);
    process.exitCode = 1;
});
