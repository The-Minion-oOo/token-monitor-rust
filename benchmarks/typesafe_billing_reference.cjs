const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const {fetchTypesafeLimits, resetBillingCache} = require(path.join(reference, 'src/shared/providers/typesafe/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'typesafe_billing_fixtures.json'), 'utf8'));
const actionId = 'a'.repeat(40);
async function main() {
    const output = {};
    for (const [name, sample] of Object.entries(fixture)) {
        resetBillingCache();
        const result = await fetchTypesafeLimits({typesafeCookie: 'session=fixture-typesafe'}, {
            now: () => Date.parse('2027-01-02T12:00:00Z'),
            fetch: async (url, options) => {
                assert.equal(new URL(url).origin, 'https://console.typesafe.ai');
                assert.equal(options.headers.Cookie, 'session=fixture-typesafe');
                if (url.includes('/api/usage')) {
                    return Response.json({buckets: []});
                }
                if (url.endsWith('/fixture.js')) {
                    return new Response('"' + actionId + '","getBillingOverviewResult"');
                }
                if (options.method === 'POST') {
                    assert.equal(options.headers['Next-Action'], actionId);
                    return new Response('0:' + JSON.stringify({ok:true,data:{billing:sample.billing}}) + '\n');
                }
                return new Response('<html><script src="/_next/fixture.js"></script></html>');
            }
        });
        assert.equal(result.status,'ok');
        assert.equal(result.balance.amount, sample.billing.balance);
        assert.equal(result.balance.currency, 'USD');
        assert.equal(result.windows[0].resetsAt, null);
        output[name] = {balance:result.balance.amount, currency:result.balance.currency};
    }
    console.log(JSON.stringify(output,null,2));
}
main().catch(error => { console.error(error);process.exitCode=1; });
