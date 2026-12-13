const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const { normalizeThirdPartyProfile, fetchThirdPartyAccount } = require(
    path.join(reference, 'src/shared/providers/thirdparty/limits.js'),
);
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'third_party_quota_fixtures.json'), 'utf8'));
const origin = 'https://deployment.example';
const rows = [
    ['newapi-account', { accessToken: 'synthetic', userId: '7' }, '/api/user/self', 'newapi_account', 'USD', 2.5],
    ['newapi-token', { apiKey: 'synthetic' }, '/api/usage/token/', 'newapi_token', 'USD', 1.5],
    ['sub2api', { accessToken: 'synthetic' }, '/api/v1/auth/me', 'sub2api', 'USD', 4.25],
    ['custom', {
        apiKey: 'synthetic', authMode: 'x-api-key', currency: 'EUR', endpointPath: '/user/balance',
        remainingPath: 'data.left', usedPath: 'data.spent', totalPath: 'data.limit', divisor: 100,
    }, '/user/balance', 'custom', 'EUR', 2.5],
];

(async () => {
    for (const [adapter, settings, route, name, currency, amount] of rows) {
        const config = normalizeThirdPartyProfile({ adapter, baseUrl: origin, ...settings });
        assert.ok(config);
        const result = await fetchThirdPartyAccount({ ...config, name }, {
            now: () => Date.parse('2027-01-01T00:02:00.000Z'),
            fetch: async (url, request) => {
                const parsed = new URL(url);
                assert.equal(parsed.origin, origin);
                if (parsed.pathname === '/api/status') {
                    assert.equal(request.headers.Authorization, undefined);
                    return { ok: true, json: async () => fixture.status };
                }
                if (parsed.pathname === route) {
                    const headers = new Headers(request.headers);
                    if (adapter === 'custom') {
                        assert.equal(headers.get('x-api-key'), 'synthetic');
                    } else {
                        assert.equal(headers.get('authorization'), 'Bearer synthetic');
                    }
                    return { ok: true, json: async () => fixture[name] };
                }
                assert.match(parsed.pathname, /\/(?:api\/data\/self|api\/v1\/usage\/(?:stats|dashboard\/stats))$/);
                return { ok: false, status: 404 };
            },
        });
        assert.equal(result.status, 'ok');
        assert.deepEqual([result.balance.currency, result.balance.amount], [currency, amount]);
        console.log(JSON.stringify({ adapter, currency, amount }));
    }
})().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
